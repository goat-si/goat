//! [RegistryAgentEngine]: one registry agent as a provider driver (resolve, probe, sign-in,
//! session list and sessions).

use goat2_engine_acp::probe::registry::ModelDiscovery;

use super::*;

type BoundDiscovery = (String, Arc<ModelDiscovery>);

/// One registry agent as a provider driver (v1 `acpRegistry` driver with `agentId`). Its launch
/// is resolved through the catalog when it is first needed: a probe never installs (v1
/// driver.ts:458-460 `allowInstall: false`), a session installs what is missing (v1 adapter.ts:350-361).
pub struct RegistryAgentEngine {
    agent_id: String,
    /// This engine, for the sign-in flows it starts (they outlive the command).
    me: Weak<RegistryAgentEngine>,
    source: Weak<SourceInner>,
    capabilities: ProviderCapabilities,
    /// Resolved launches keyed by canonical [RegistrySettings] JSON so instances with distinct
    /// overrides (or updated settings) never share a stale launch. Every session, probe and
    /// sign-in holds an `Arc`, so replaced launches (and temp folder leases) live until done.
    resolved: tokio::sync::Mutex<HashMap<String, Arc<RegistryAgentFactory>>>,
    /// v1 setup flags from each instance's latest probe (driverSnapshots.ts:69-79; v1 has one
    /// driver per instance). The host reads them per instance ([Self::instance_setup]).
    setup: Mutex<SetupFlags>,
    /// Sign-in methods each instance's agent advertised, with the environment binding they were
    /// read under (v1 auth.ts `knownMethods`, keyed by version and spawn fingerprint).
    pub(super) methods: Mutex<HashMap<String, (String, Vec<ProbeAuthMethod>)>>,
    /// Running sign-ins, one per instance (v1 ProviderAuthFlow): kept here, so a flow lives on
    /// between the commands that start, answer and cancel it.
    flows: Arc<SignInFlows>,
    /// Per instance: the sign-in GOAT confirmed (v1 authenticationState.ts).
    confirmed: Mutex<HashMap<String, Arc<ConfirmedSignIn>>>,
    /// Probes that went on waiting for the person's consent, per instance.
    detached: Arc<Mutex<HashMap<String, Detached>>>,
    /// One probe per instance at a time: a second waits until the first answered or went on
    /// detached (two would both ask the person, and the coordinator declines the older).
    probing: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Per instance: the launch binding its ACP session pages were listed under, and their
    /// continuation tokens. Another instance, or this one under other settings or environment,
    /// never reads them.
    session_pages: Mutex<HashMap<String, BoundSessionPages>>,
    /// Per-instance Plan mode support observed during the latest probe session.
    plan_mode_supported: Mutex<HashMap<String, bool>>,
    /// Per-instance options scoped to the exact launch settings and environment.
    model_discovery: Mutex<HashMap<String, BoundDiscovery>>,
}

/// An instance's launch binding and the session pages listed under it.
type BoundSessionPages = (String, Arc<Mutex<SessionPageStore>>);

impl RegistryAgentEngine {
    pub(super) fn new(agent_id: &str, local: bool, source: Weak<SourceInner>) -> Arc<Self> {
        // The agent's flavor flags (v1 adapter.ts:274-282 reads only the agent id / command).
        let capabilities = RegistryAgentFlavor::new(
            agent_id,
            LaunchCommand::new(agent_id, Vec::<String>::new()),
            local,
        )
        .capabilities();
        Arc::new_cyclic(|me| Self {
            agent_id: agent_id.to_owned(),
            me: me.clone(),
            source,
            capabilities,
            resolved: tokio::sync::Mutex::new(HashMap::new()),
            setup: Mutex::new(SetupFlags::default()),
            methods: Mutex::new(HashMap::new()),
            flows: Arc::default(),
            confirmed: Mutex::new(HashMap::new()),
            detached: Arc::default(),
            probing: Mutex::new(HashMap::new()),
            session_pages: Mutex::new(HashMap::new()),
            plan_mode_supported: Mutex::new(HashMap::new()),
            model_discovery: Mutex::new(HashMap::new()),
        })
    }

    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }

    fn source(&self) -> Result<Arc<SourceInner>, EngineError> {
        self.source
            .upgrade()
            .ok_or_else(|| EngineError::Unavailable("the ACP registry has stopped".into()))
    }

    fn settings_for(&self, source: &SourceInner, instance_id: &str) -> RegistrySettings {
        lock(&source.instance_settings)
            .get(instance_id)
            .cloned()
            .unwrap_or_else(|| registry_agent_settings(&self.agent_id))
    }

    async fn resolve(
        &self,
        source: &SourceInner,
        settings: &RegistrySettings,
        allow_install: bool,
    ) -> Result<Arc<RegistryAgentFactory>, RegistryError> {
        let key = serde_json::to_string(settings).unwrap_or_default();
        let mut resolved = self.resolved.lock().await;
        if let Some(built) = resolved.get(&key) {
            return Ok(Arc::clone(built));
        }
        let mut built = registry_agent_factory(
            &source.catalog,
            &source.data_dir,
            settings,
            &source.data_dir,
            allow_install,
        )
        .await?;
        if let Some(sink) = source.tool_output_sink.get() {
            built.factory = built.factory.with_tool_output_sink(Arc::clone(sink));
        }
        if let Some(probe) = source.desktop_control.get() {
            built.factory = built.factory.with_desktop_control_probe(Arc::clone(probe));
        }
        let built = Arc::new(built);
        resolved.insert(key, Arc::clone(&built));
        Ok(built)
    }

    /// The next session or probe resolves again; the old launch lives on only in what runs on it.
    pub(super) async fn forget_resolved(&self) {
        self.resolved.lock().await.clear();
        // Another version may advertise other sign-in methods.
        lock(&self.methods).clear();
        lock(&self.model_discovery).clear();
    }

    pub(super) fn clear_instance_methods(&self, instance_id: &str) {
        lock(&self.methods).remove(instance_id);
        lock(&self.model_discovery).remove(instance_id);
    }

    // Register before the first await so a settings or credential change can
    // invalidate even a probe that is still resolving its launch.
    fn probe_settings(
        &self,
        source: &SourceInner,
        target: &ProviderTarget,
    ) -> (RegistrySettings, Option<Arc<ModelDiscovery>>) {
        let id = target.instance_id.as_str();
        let settings_by_instance = lock(&source.instance_settings);
        let settings = settings_by_instance
            .get(id)
            .cloned()
            .unwrap_or_else(|| registry_agent_settings(&self.agent_id));
        if settings.source != Source::Local {
            return (settings, None);
        }
        let key = self.binding(source, &settings, &instance_env(target));
        let mut states = lock(&self.model_discovery);
        let entry = states
            .entry(id.to_owned())
            .or_insert_with(|| (key.clone(), Arc::default()));
        if entry.0 != key {
            *entry = (key, Arc::default());
        }
        (settings, Some(Arc::clone(&entry.1)))
    }

    fn follow_up_discovery(
        &self,
        source: &SourceInner,
        instance: &str,
        discovery: &Arc<ModelDiscovery>,
        status: &RegistryStatus,
    ) {
        let states = lock(&self.model_discovery);
        if status.probe.is_some()
            && states
                .get(instance)
                .is_some_and(|(_, active)| Arc::ptr_eq(active, discovery))
            && discovery.take_follow_up()
        {
            let _ = source.probe_done.send(instance.to_owned());
        }
    }

    /// v1 `bindingFor` for this agent: its settings, the instance environment and the host's.
    fn binding(
        &self,
        source: &SourceInner,
        settings: &RegistrySettings,
        env: &BTreeMap<String, String>,
    ) -> String {
        binding(settings, env, &source.host_environment)
    }

    fn confirmed(&self, source: &SourceInner, instance_id: &str) -> Arc<ConfirmedSignIn> {
        lock(&self.confirmed)
            .entry(instance_id.to_owned())
            .or_insert_with(|| {
                Arc::new(ConfirmedSignIn::open(
                    &source.data_dir.join("caches"),
                    instance_id,
                ))
            })
            .clone()
    }

    /// The instance's advertised sign-in methods: from its last probe under the same
    /// environment, else read from a fresh `initialize` (v1 auth.ts:135-180).
    async fn known_methods(
        &self,
        source: &SourceInner,
        target: &ProviderTarget,
    ) -> Result<Vec<ProbeAuthMethod>, String> {
        let instance = target.instance_id.as_str();
        let settings = self.settings_for(source, instance);
        let key = self.binding(source, &settings, &instance_env(target));
        if let Some((seen, methods)) = lock(&self.methods).get(instance)
            && *seen == key
        {
            return Ok(methods.clone());
        }
        let factory = self
            .resolve(source, &settings, false)
            .await
            .map_err(|_| PREPARE_FIRST.to_owned())?;
        let methods = sign_in::discover_methods(&factory.factory, target, &source.data_dir).await?;
        lock(&self.methods).insert(instance.to_owned(), (key, methods.clone()));
        Ok(methods)
    }

    /// v1 `acpSessionManagement.listSessions` (driverSessionManagement.ts:74-83): one page of the
    /// sessions the instance's agent keeps for `cwd`, from a `cursor` an earlier page returned.
    /// An agent that does not advertise `sessionCapabilities.list` answers
    /// [ListSessionsError::Unsupported] without being asked.
    pub async fn list_sessions(
        &self,
        target: &ProviderTarget,
        cwd: &Path,
        cursor: Option<&str>,
    ) -> Result<AcpRegistryListSessionsResult, ListSessionsError> {
        let source = self
            .source()
            .map_err(|error| ListSessionsError::Agent(error.to_string()))?;
        let instance = target.instance_id.as_str();
        let settings = self.settings_for(&source, instance);
        let key = self.binding(&source, &settings, &instance_env(target));
        let store = {
            let mut pages = lock(&self.session_pages);
            let entry = pages
                .entry(instance.to_owned())
                .or_insert_with(|| (key.clone(), Arc::default()));
            if entry.0 != key {
                *entry = (key, Arc::default());
            }
            Arc::clone(&entry.1)
        };
        let factory = self
            .resolve(&source, &settings, false)
            .await
            .map_err(|_| ListSessionsError::Agent(PREPARE_FIRST_TO_LIST.to_owned()))?;
        session_list::list_sessions(&factory.factory, target, cwd, cursor, &store).await
    }

    /// The instance's setup flags from its latest probe (none yet: it cannot sign in).
    pub fn instance_setup(&self, instance_id: &str) -> ProviderSetup {
        lock(&self.setup)
            .per_instance
            .get(instance_id)
            .cloned()
            .unwrap_or_else(not_set_up)
    }

    /// Forget the instance's setup flags (it reads as not set up until its next probe).
    pub fn clear_instance_setup(&self, instance_id: &str) {
        lock(&self.setup).per_instance.remove(instance_id);
        lock(&self.plan_mode_supported).remove(instance_id);
        lock(&self.model_discovery).remove(instance_id);
    }

    /// Forget all cached per-instance setup, advertised methods, active flows, and detached probes.
    pub fn clear_deleted_instance(&self, instance_id: &str) {
        self.clear_instance_setup(instance_id);
        self.clear_instance_methods(instance_id);
        lock(&self.session_pages).remove(instance_id);
        lock(&self.probing).remove(instance_id);
        lock(&self.confirmed).remove(instance_id);
        self.flows.end(instance_id);
        if let Some(Detached::Running { abort, .. }) = lock(&self.detached).remove(instance_id) {
            abort.abort();
        }
    }
}

/// Setup flags per instance, and the ones noted last.
#[derive(Default)]
struct SetupFlags {
    per_instance: HashMap<String, ProviderSetup>,
    last: Option<ProviderSetup>,
}

pub(super) fn not_set_up() -> ProviderSetup {
    ProviderSetup {
        can_authenticate: false,
        can_install: false,
        documentation_url: None,
    }
}

/// v1 auth.ts:145-146.
const PREPARE_FIRST: &str = "Prepare this ACP agent before signing in.";
const PREPARE_FIRST_TO_LIST: &str = "Prepare this ACP agent before listing its sessions.";

/// The instance's own environment variables (the host's secrets file), as its sessions get them.
fn instance_env(target: &ProviderTarget) -> BTreeMap<String, String> {
    target
        .launch
        .as_ref()
        .map(|l| l.env.clone())
        .unwrap_or_default()
}

/// v1 `AcpRegistryInspection` as the probe snapshot reads it (snapshotReadiness.ts).
fn probe_inspection(inspection: Inspection) -> Option<ProbeInspection> {
    Some(match inspection {
        Inspection::Ready { .. } => return None,
        Inspection::Unconfigured => ProbeInspection::Unconfigured,
        Inspection::NotFound { agent_id } => ProbeInspection::NotFound { agent_id },
        Inspection::Unsupported { agent_id, version } => ProbeInspection::Unsupported {
            agent_id,
            version: Some(version),
        },
        Inspection::MissingRunner {
            version,
            distribution,
            runner,
            ..
        } => ProbeInspection::MissingRunner {
            local: distribution == LaunchKind::Local,
            runner: runner.unwrap_or_default(),
            version,
        },
        Inspection::Unprepared {
            agent_id, version, ..
        } => ProbeInspection::Unprepared {
            agent_id,
            version: Some(version),
        },
    })
}

#[async_trait]
impl EngineFactory for RegistryAgentEngine {
    /// The accounts of one agent share this engine, but each has its own launch settings.
    fn supports_plan_mode(&self, instance_id: &str, probe: &ProviderProbeResult) -> bool {
        probe.installed
            && probe.status == ServerProviderState::Ready
            && lock(&self.plan_mode_supported)
                .get(instance_id)
                .is_some_and(|supported| *supported)
    }
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.start_gated(spec, None).await
    }

    /// P0-01.8: the registry agent's ACP factory passes the session's instructions through the
    /// gate ([goat2_engine_acp::AcpEngineFactory]); [OnLaunch] forwards the turn gates.
    fn send_gate_support(&self) -> bool {
        true
    }

    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        let source = self.source()?;
        let instance_id = spec
            .instance
            .as_ref()
            .map(|t| t.instance_id.as_str())
            .unwrap_or_else(|| spec.engine.provider_instance_id.as_str());
        let settings = self.settings_for(&source, instance_id);
        let launch = self
            .resolve(&source, &settings, true)
            .await
            .map_err(|e| EngineError::StartFailed(e.detail))?;
        let mut handle = launch.factory.start_gated(spec, gate).await?;
        handle.session = Box::new(OnLaunch {
            session: handle.session,
            _launch: launch,
        });
        Ok(handle)
    }

    async fn generate_text(
        &self,
        target: &ProviderTarget,
        request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        let source = self.source()?;
        let settings = self.settings_for(&source, target.instance_id.as_str());
        let launch = self
            .resolve(&source, &settings, false)
            .await
            .map_err(|e| EngineError::StartFailed(e.detail))?;
        launch.factory.generate_text(target, request).await
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities.clone()
    }

    fn screen_approval_identity(&self) -> bool {
        true
    }

    async fn checked_program(&self, target: &ProviderTarget) -> Option<std::path::PathBuf> {
        let source = self.source().ok()?;
        let settings = self.settings_for(&source, target.instance_id.as_str());
        let launch = self.resolve(&source, &settings, false).await.ok()?;
        launch.factory.checked_program(target).await
    }

    /// A model refresh (`refresh_models`) first reloads the registry index
    /// ([SourceInner::reload_index], v1 `invalidateCaches`); otherwise as [Self::probe_instance].
    /// An explicit refresh also forgets learned options for this instance.
    async fn probe_instance_with(
        &self,
        target: &ProviderTarget,
        options: &goat2_engine_api::ProbeOptions,
    ) -> Result<ProviderProbeResult, EngineError> {
        let host_deadline = tokio::time::Instant::now() + crate::providers::PROBE_DEADLINE;
        if options.refresh_models {
            lock(&self.model_discovery).remove(target.instance_id.as_str());
            self.source()?.reload_index(options.refresh()).await;
        }
        self.probe_instance_within(target, host_deadline).await
    }

    /// v1 `checkAcpRegistryProviderStatus` (driverSnapshots.ts:207-277): inspect without
    /// installing; only a ready agent is probed, with its URL sign-in held by the coordinator for
    /// this instance (probe.ts:466-487). The row's sign-in reads as v1's driver applies it: the
    /// sign-in GOAT confirmed turns `unknown` into `authenticated`, an `unauthenticated` probe
    /// clears it (driver.ts:257-269); the setup flags follow driverSnapshots.ts:69-79.
    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        let host_deadline = tokio::time::Instant::now() + crate::providers::PROBE_DEADLINE;
        self.probe_instance_within(target, host_deadline).await
    }

    /// Without an instance: the flags of the instance probed last (the host asks per instance,
    /// [crate::providers::RegistryAgents::setup]).
    fn setup(&self) -> ProviderSetup {
        lock(&self.setup).last.clone().unwrap_or_else(not_set_up)
    }

    /// v1 auth.ts:166-176 over the methods the instance's agent advertised.
    async fn auth_methods(
        &self,
        target: &ProviderTarget,
    ) -> Result<Vec<ProviderAuthMethod>, EngineError> {
        let source = self.source()?;
        Ok(sign_in::provider_auth_methods(
            &self
                .known_methods(&source, target)
                .await
                .map_err(EngineError::Unavailable)?,
        ))
    }

    /// v1 auth.ts:234-335 in v1's flow (providerAuthFlow.ts:264-396): `starting` at once with
    /// the methods known so far; the flow's work then reads the agent's methods (:301-303),
    /// runs the chosen one (else the configured one, else the first) on a fresh agent process,
    /// keeps an env_var method's values as the instance's environment variables once the agent
    /// opened a session with them, and remembers the sign-in for the probe (driver.ts:798-812).
    /// The host refuses a disabled instance first (v1 auth.ts:238-239).
    async fn auth_start(
        &self,
        target: &ProviderTarget,
        method_id: Option<String>,
        updates: tokio::sync::mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        let source = self.source()?;
        let engine = self
            .me
            .upgrade()
            .ok_or_else(|| EngineError::Unavailable("the ACP registry has stopped".into()))?;
        lock(&self.model_discovery).remove(target.instance_id.as_str());
        // A probe waiting for this instance's URL consent ends: the sign-in replaces it (v1
        // interrupts background probes for a foreground start, AcpRegistryRuntimeCoordinator.ts);
        // the host checks the instance again when the flow ends.
        if let Some(Detached::Running { abort, .. }) =
            lock(&self.detached).remove(target.instance_id.as_str())
        {
            abort.abort();
        }
        let known = lock(&self.methods)
            .get(target.instance_id.as_str())
            .map(|(_, m)| sign_in::provider_auth_methods(m))
            .unwrap_or_default();
        let target = target.clone();
        let instance = target.instance_id.clone();
        Ok(self
            .flows
            .start(&instance, known, updates, move |flow| async move {
                let settings = engine.settings_for(&source, target.instance_id.as_str());
                let advertised = engine.known_methods(&source, &target).await?;
                let listed = sign_in::provider_auth_methods(&advertised);
                flow.methods(listed.clone());
                let configured = settings.auth_method_id.clone();
                let chosen = method_id
                    .or_else(|| (!configured.is_empty()).then_some(configured))
                    .or_else(|| listed.first().map(|m| m.id.clone()));
                let method = chosen
                    .filter(|id| listed.iter().any(|m| &m.id == id))
                    .and_then(|id| advertised.into_iter().find(|m| m.id == id));
                let Some(method) = method else {
                    return Err("The provider did not advertise this sign-in method.".to_owned());
                };
                let factory = engine
                    .resolve(&source, &settings, false)
                    .await
                    .map_err(|_| PREPARE_FIRST.to_owned())?;
                let values =
                    sign_in::sign_in(&factory.factory, &target, &source.data_dir, &method, &flow)
                        .await?;
                let mut env = instance_env(&target);
                if !values.is_empty() {
                    let store = source
                        .environment_store
                        .get()
                        .ok_or("This GOAT 2 host cannot keep sign-in values.")?;
                    store.store(target.instance_id.as_str(), values.clone())?;
                    env.extend(values);
                }
                engine
                    .confirmed(&source, target.instance_id.as_str())
                    .set(&engine.binding(&source, &settings, &env), true);
                Ok(())
            }))
    }

    async fn auth_respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<ProviderAuthState, EngineError> {
        self.flows.respond(
            target.instance_id.as_str(),
            flow_id,
            interaction_id,
            response,
        )
    }

    async fn auth_complete(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        self.flows
            .complete(target.instance_id.as_str(), flow_id, callback_url)
            .await
    }

    async fn auth_cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        self.flows.cancel(target.instance_id.as_str(), flow_id)
    }

    /// v1 auth.ts:336-363 and providerAuthFlow.ts:488-530: a running sign-in ends, the values a
    /// credentials sign-in kept leave the instance's environment, the remembered sign-in is
    /// cleared, and then the agent signs out (ACP `logout`) when it advertises it. Signing out
    /// is always possible: the first three happen whatever the agent does (v1 refuses a sign-out
    /// of an agent without ACP logout and keeps the key). The agent's logout runs on `target`,
    /// so it still sees what it signed in with; its failure is the command's error.
    async fn auth_logout(&self, target: &ProviderTarget) -> Result<ProviderAuthState, EngineError> {
        let source = self.source()?;
        let instance = target.instance_id.as_str();
        lock(&self.model_discovery).remove(instance);
        self.flows.end(instance);
        // A probe waiting for URL consent runs on the agent as it was before the sign-out (with
        // the key being removed): it ends, as for a sign-in start, and the next check is fresh.
        if let Some(Detached::Running { abort, .. }) = lock(&self.detached).remove(instance) {
            abort.abort();
        }
        let forgotten = match source.environment_store.get() {
            Some(store) => store.forget(instance),
            None => Ok(Vec::new()),
        };
        let mut env = instance_env(target);
        for name in forgotten.as_deref().unwrap_or_default() {
            env.remove(name);
        }
        let settings = self.settings_for(&source, instance);
        self.confirmed(&source, instance)
            .set(&self.binding(&source, &settings, &env), false);
        forgotten.map_err(EngineError::Unavailable)?;
        // An agent that cannot be resolved now (not installed) runs no logout.
        if let Ok(factory) = self.resolve(&source, &settings, false).await {
            sign_in::sign_out(&factory.factory, target, &source.data_dir)
                .await
                .map_err(EngineError::Unavailable)?;
        }
        let methods = lock(&self.methods)
            .get(instance)
            .map(|(_, m)| sign_in::provider_auth_methods(m));
        Ok(ProviderAuthState {
            instance_id: target.instance_id.clone(),
            phase: ProviderAuthPhase::Idle,
            flow_id: None,
            authorization_url: None,
            expires_at: None,
            message: Some("Signed out.".into()),
            methods,
            interaction: None,
            credential_owner: None,
            loopback_relay: None,
            failure: None,
        })
    }
}

impl RegistryAgentEngine {
    pub(super) async fn probe_instance_within(
        &self,
        target: &ProviderTarget,
        host_deadline: tokio::time::Instant,
    ) -> Result<ProviderProbeResult, EngineError> {
        let source = self.source()?;
        let instance_id = target.instance_id.as_str().to_owned();
        let (settings, discovery) = self.probe_settings(&source, target);
        let snapshot = |inspection: &ProbeInspection| {
            checked_registry_snapshot(
                true,
                &settings,
                crate::util::now_rfc3339(),
                inspection,
                None,
                None,
                None,
            )
        };
        let not_ready = |row: ProviderProbeResult| {
            self.note_setup(target.instance_id.as_str(), false, None);
            Ok(row)
        };
        let documentation_url = match source.catalog.inspect(&settings, None).await {
            Err(error) => {
                return not_ready(snapshot(&ProbeInspection::Failed {
                    message: format!("Could not inspect ACP Registry agent: {}", error.detail),
                }));
            }
            Ok(Inspection::Ready {
                documentation_url, ..
            }) => documentation_url,
            Ok(inspection) => {
                let inspection = probe_inspection(inspection).expect("not ready");
                return not_ready(snapshot(&inspection));
            }
        };
        let launch = match self.resolve(&source, &settings, false).await {
            Ok(launch) => launch,
            Err(error) => {
                return not_ready(snapshot(&ProbeInspection::Failed {
                    message: format!("Could not inspect ACP Registry agent: {}", error.detail),
                }));
            }
        };
        let mut factory = launch.factory.clone();
        let turn = lock(&self.probing)
            .entry(instance_id.clone())
            .or_default()
            .clone();
        let turn_guard = turn.lock_owned().await;
        let discovery = discovery.filter(|_| factory.probe_config().discover_all_model_options);
        if let Some(state) = &discovery {
            state.wait_for_restore().await;
            let mut config = factory.probe_config().clone();
            config.model_discovery = Some(Arc::clone(state));
            config.discovery_deadline = Some(host_deadline);
            factory = factory.with_probe_config(config);
        }
        // A probe that went on waiting for consent: its result once it ended, else the row it
        // showed (one probe per instance at a time).
        {
            let mut detached = lock(&self.detached);
            match detached.remove(&instance_id) {
                Some(Detached::Done {
                    status,
                    usage_epoch,
                }) => {
                    drop(detached);
                    let status = (*status)?;
                    if let Some(discovery) = &discovery {
                        self.follow_up_discovery(&source, &instance_id, discovery, &status);
                    }
                    return Ok(self.checked_row(
                        &source,
                        &settings,
                        target,
                        status,
                        documentation_url,
                        usage_epoch,
                    ));
                }
                Some(Detached::Running { abort, row }) => {
                    let shown = (*row).clone();
                    detached.insert(instance_id, Detached::Running { abort, row });
                    return Ok(shown);
                }
                None => {}
            }
        }
        // Capture usage_epoch BEFORE launching the probe so a probe that races a credential
        // change, disable, or delete cannot publish stale quota into the new account.
        let usage_epoch = source
            .usage_sink
            .get()
            .map_or(0, |sink| sink.usage_epoch(instance_id.as_str()));
        let version = factory.probe_config().registry_version.clone();
        // v1 probe.ts:466-487: the agent's URL sign-in waits for consent through the coordinator,
        // open as long as the probe itself runs (its deadline from now), unless a provider
        // sign-in of the instance runs (v1 background probes yield to it).
        let timeout =
            resolve_provider_probe_timeout("acp_registry", PROBE_TIMEOUT_MS, &instance_env(target));
        let ends = tokio::time::Instant::now() + timeout;
        let (asked_tx, asked_rx) = tokio::sync::oneshot::channel::<()>();
        let factory = if self.flows.current(&instance_id).is_some() {
            factory
        } else {
            let waiting = Arc::downgrade(&source);
            let instance_id = instance_id.clone();
            let asked = Arc::new(Mutex::new(Some(asked_tx)));
            factory.with_url_auth(Arc::new(move |action| {
                let waiting = waiting.clone();
                let instance_id = instance_id.clone();
                let ttl = ends.saturating_duration_since(tokio::time::Instant::now());
                if let Some(asked) = lock(&asked).take() {
                    let _ = asked.send(());
                }
                Box::pin(async move {
                    match waiting.upgrade() {
                        Some(source) => {
                            source
                                .coordinator
                                .request_url_authentication_within(&instance_id, action, ttl)
                                .await
                        }
                        None => false,
                    }
                })
            }))
        };
        let quota_reader = if settings.read_mini_max_code_quota {
            source.quota_http.as_ref().map(|http| {
                lock(&source.quota_readers)
                    .entry(instance_id.clone())
                    .or_insert_with(|| Arc::new(MiniMaxCodeQuotaReader::new(Arc::clone(http))))
                    .clone()
            })
        } else {
            None
        };
        let probing = target.clone();
        let task = tokio::spawn(async move {
            let _launch = launch;
            goat2_engine_acp::probe::probe_registry_instance_with_quota(
                &factory,
                &probing,
                quota_reader.as_deref(),
            )
            .await
        });
        // Dropped with this future (the host's probe deadline): aborts the probe while keeping the
        // per-instance turn lock held until any cancellation-triggered model restoration finishes.
        let mut guard = ProbeCancelGuard {
            task: Some(task),
            turn: Some(turn_guard),
            discovery: discovery.clone(),
        };
        let asked = async {
            if asked_rx.await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            joined = async {
                match guard.task.as_mut() {
                    Some(task) => task.await,
                    None => std::future::pending().await,
                }
            } => {
                guard.task = None;
                let status = joined.map_err(|_| stopped())??;
                if let Some(discovery) = &discovery {
                    self.follow_up_discovery(&source, &instance_id, discovery, &status);
                }
                Ok(self.checked_row(&source, &settings, target, status, documentation_url, usage_epoch))
            }
            () = asked => {
                // Consent requested: the list shows the sign-in now (v1 publishes it on its first
                // snapshot, driverSnapshots.ts:108-120, probe.ts:478-487) and the probe goes on
                // detached; when it ends the host refreshes the instance and gets its result here.
                let row = waiting_row(&settings, version);
                let Some(task) = guard.task.take() else {
                    return Ok(row);
                };
                let handle = task.abort_handle();
                lock(&self.detached).insert(
                    instance_id.clone(),
                    Detached::Running { abort: handle, row: Box::new(row.clone()) },
                );
                let detached = Arc::clone(&self.detached);
                let done = Arc::downgrade(&source);
                tokio::spawn(async move {
                    let status = task.await.unwrap_or_else(|_| Err(stopped()));
                    let mut entries = lock(&detached);
                    if matches!(entries.get(&instance_id), Some(Detached::Running { .. })) {
                        entries.insert(
                            instance_id.clone(),
                            Detached::Done {
                                status: Box::new(status),
                                usage_epoch,
                            },
                        );
                        drop(entries);
                        if let Some(source) = done.upgrade() {
                            let _ = source.probe_done.send(instance_id);
                        }
                    }
                });
                Ok(row)
            }
        }
    }

    /// v1's driver over a finished check (driver.ts:257-269, driverSnapshots.ts:69-79): the
    /// advertised sign-in methods kept, the setup flags, and the sign-in GOAT confirmed.
    pub(super) fn checked_row(
        &self,
        source: &SourceInner,
        settings: &RegistrySettings,
        target: &ProviderTarget,
        status: RegistryStatus,
        documentation_url: Option<String>,
        usage_epoch: u64,
    ) -> ProviderProbeResult {
        let mut row = status.provider;
        let methods = match (&status.probe, &status.error) {
            (Some(probe), _) => Some(probe.auth_methods.clone()),
            (None, Some(error)) if !error.auth_methods.is_empty() => {
                Some(error.auth_methods.clone())
            }
            _ => None,
        };
        let env = instance_env(target);
        let binding = self.binding(source, settings, &env);
        if let Some(methods) = &methods {
            lock(&self.methods).insert(
                target.instance_id.as_str().to_owned(),
                (binding.clone(), methods.clone()),
            );
        }
        // v1 driverSnapshots.ts:72-78: a probe session needs advertised methods; a failed one
        // needs a configured agent id (or local command path).
        let configured = if settings.source == Source::Local {
            !settings.command_path.trim().is_empty()
        } else {
            !self.agent_id.is_empty()
        };
        if let Some(probe) = &status.probe {
            lock(&self.plan_mode_supported).insert(
                target.instance_id.as_str().to_owned(),
                probe.supports_plan_mode,
            );
        } else {
            lock(&self.plan_mode_supported).remove(target.instance_id.as_str());
        }
        self.note_setup(
            target.instance_id.as_str(),
            row.installed
                && match &status.probe {
                    Some(probe) => !probe.auth_methods.is_empty(),
                    None => configured,
                },
            documentation_url,
        );
        let confirmed = self.confirmed(source, target.instance_id.as_str());
        match row.auth.status {
            ServerProviderAuthStatus::Unauthenticated => confirmed.set(&binding, false),
            ServerProviderAuthStatus::Unknown
                if row.installed
                    && row.status != ServerProviderState::Disabled
                    && confirmed.get(&binding) =>
            {
                row.auth.status = ServerProviderAuthStatus::Authenticated;
            }
            _ => {}
        }
        if let Some(sink) = source.usage_sink.get() {
            match status.usage {
                Some(QuotaReading::Reading(limits)) => {
                    sink.record(
                        usage_epoch,
                        minimax_usage_snapshot(&target.instance_id, limits),
                    );
                }
                Some(QuotaReading::SignedOut) => {
                    sink.clear(target.instance_id.as_str(), usage_epoch);
                }
                Some(QuotaReading::KeepLast) | None => {}
            }
        }
        row
    }

    fn note_setup(
        &self,
        instance_id: &str,
        can_authenticate: bool,
        documentation_url: Option<String>,
    ) {
        let flags = ProviderSetup {
            can_authenticate,
            can_install: false,
            documentation_url,
        };
        let mut setup = lock(&self.setup);
        setup
            .per_instance
            .insert(instance_id.to_owned(), flags.clone());
        setup.last = Some(flags);
    }
}

struct ProbeCancelGuard {
    task: Option<tokio::task::JoinHandle<Result<RegistryStatus, EngineError>>>,
    turn: Option<tokio::sync::OwnedMutexGuard<()>>,
    discovery: Option<Arc<ModelDiscovery>>,
}

impl Drop for ProbeCancelGuard {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            let turn = self.turn.take();
            let discovery = self.discovery.take();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    let _ = task.await;
                    if let Some(discovery) = discovery {
                        discovery.wait_for_restore().await;
                    }
                    drop(turn);
                });
            }
        }
    }
}

fn stopped() -> EngineError {
    EngineError::Unavailable("The status check stopped.".into())
}

/// v1 probe.ts:72 `PROBE_TIMEOUT_MS`.
const PROBE_TIMEOUT_MS: u64 = 60_000;

/// The row of a ready agent whose probe waits for the person's sign-in consent: v1's
/// checking snapshot (driverSnapshots.ts:122-137), with the install it found. The host puts the
/// waiting sign-in on it as `auth.action`.
fn waiting_row(settings: &RegistrySettings, version: Option<String>) -> ProviderProbeResult {
    let mut row = checked_registry_snapshot(
        true,
        settings,
        crate::util::now_rfc3339(),
        &ProbeInspection::Ready { version },
        None,
        None,
        None,
    );
    row.status = ServerProviderState::Warning;
    row.message = Some("Checking ACP Registry agent readiness...".into());
    row
}
