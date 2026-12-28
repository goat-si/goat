//! The ACP registry catalog and [RegistrySource]: registry agent settings, the catalog commands
//! (search, prepare, uninstall, URL sign-in consent) and one [RegistryAgentEngine] per agent.

use goat2_engine_acp::computer_use::{ComputerUseArbitration, DesktopControlProbe};

use super::*;

/// The ACP registry catalog (index cache, managed installs) under the data dir, v1's layout
/// (`caches`, `tools`, `userdata/antigravity-tmp/acp-registry`), on HTTPS transports.
pub type RegistryCatalog = AcpRegistryCatalog<HttpsFetch>;

pub fn registry_catalog(data_dir: &Path) -> Result<RegistryCatalog, String> {
    Ok(AcpRegistryCatalog::new(
        CatalogOptions::under(data_dir),
        HttpsFetch::new()?,
        Arc::new(HttpsDownload::new()?),
        HostContext::current(),
    ))
}

/// v1 settings for a registry agent or built-in local preset (`omp`, `minimax-code`) named by
/// `acpAgentId`.
pub fn registry_agent_settings(agent_id: &str) -> RegistrySettings {
    if let Some(preset) = LocalPreset::find(agent_id) {
        return RegistrySettings {
            agent_id: agent_id.to_owned(),
            ..preset.settings()
        };
    }
    RegistrySettings {
        agent_id: agent_id.to_owned(),
        ..RegistrySettings::default()
    }
}

/// Build [RegistrySettings] for an `acpRegistry` provider instance from its optional `acpAgentId`
/// and per-instance `config` keys (`source`, `commandPath`, `commandArgs`, `authMethodId`,
/// `distribution`, `readMiniMaxCodeQuota`, `refusalFallbackModels`, `computerUseArbitration`). Built-in local presets (`omp`, `minimax-code`) supply
/// default `source: local`, `commandPath`, and `commandArgs` unless explicitly overridden.
pub fn registry_agent_settings_from_config(
    agent_id: Option<&str>,
    config: &BTreeMap<String, String>,
) -> RegistrySettings {
    use crate::providers::settings as cfg;

    let agent_id = agent_id.map(str::trim).filter(|id| !id.is_empty());
    let explicit_source = config.get(cfg::SOURCE).map(|s| s.trim());
    let mut settings = match (explicit_source, agent_id.and_then(LocalPreset::find)) {
        (Some("registry"), _) => RegistrySettings {
            source: Source::Registry,
            agent_id: agent_id.unwrap_or_default().to_owned(),
            ..RegistrySettings::default()
        },
        (_, Some(preset)) => RegistrySettings {
            agent_id: agent_id.unwrap_or_default().to_owned(),
            ..preset.settings()
        },
        _ => RegistrySettings {
            agent_id: agent_id.unwrap_or_default().to_owned(),
            ..RegistrySettings::default()
        },
    };
    match explicit_source {
        Some("local") => settings.source = Source::Local,
        Some("registry") => settings.source = Source::Registry,
        _ => {}
    }
    if let Some(command_path) = config
        .get(cfg::COMMAND_PATH)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        settings.command_path = if command_path == "~" || command_path.starts_with("~/") {
            cfg::expand_home(command_path)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| command_path.to_owned())
        } else {
            command_path.to_owned()
        };
    }
    if let Some(raw_args) = config.get(cfg::COMMAND_ARGS) {
        settings.command_args = cfg::parse_command_args(raw_args);
    }
    if let Some(auth_method_id) = config.get(cfg::AUTH_METHOD_ID) {
        settings.auth_method_id = auth_method_id.trim().to_owned();
    }
    if let Some(distribution) = config.get(cfg::DISTRIBUTION).map(|s| s.trim()) {
        settings.distribution = match distribution {
            "binary" => DistributionPreference::Binary,
            "npx" => DistributionPreference::Npx,
            "uvx" => DistributionPreference::Uvx,
            _ => DistributionPreference::Auto,
        };
    }
    if let Some(quota) = config.get(cfg::READ_MINIMAX_CODE_QUOTA) {
        settings.read_mini_max_code_quota = quota.trim().eq_ignore_ascii_case("true");
    }
    if let Some(models) = config.get(cfg::REFUSAL_FALLBACK_MODELS) {
        settings.refusal_fallback_models =
            goat2_engine_acp::registry::settings::usable_fallback_models(models.split(','));
    }
    if let Some(arbitration) = config
        .get(cfg::COMPUTER_USE_ARBITRATION)
        .and_then(|value| ComputerUseArbitration::parse(value))
    {
        settings.computer_use_arbitration = arbitration;
    }
    settings
}

/// One registry agent's factory and the runtime temp folder it owns while it is in use.
pub struct RegistryAgentFactory {
    pub factory: AcpEngineFactory,
    /// Released when dropped; keep it as long as the factory starts sessions.
    pub runtime_temp: Option<RuntimeTempLease>,
}

/// A factory for the registry agent `settings` names, resolved through `catalog` (v1 registry
/// adapter: index lookup, install when `allow_install`, command path, session environment), with
/// the host's attachment lookup and the MCP bridge, and the settings as its probe settings. The
/// providers module calls this once a provider target carries the instance's agent id.
pub async fn registry_agent_factory<F: RegistryFetch>(
    catalog: &AcpRegistryCatalog<F>,
    data_dir: &Path,
    settings: &RegistrySettings,
    cwd: &Path,
    allow_install: bool,
) -> Result<RegistryAgentFactory, RegistryError> {
    let launch = catalog.launch(settings, cwd, None, allow_install).await?;
    let probe = ProbeConfig {
        registry: Some(settings.clone()),
        discover_all_model_options: launch.flavor.kind()
            == goat2_engine_acp::registry::agents::AgentKind::Omp,
        registry_version: launch.resolved.agent.as_ref().and_then(|a| {
            let trimmed = a.version.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }),
        ..ProbeConfig::default()
    };
    Ok(RegistryAgentFactory {
        factory: host_factory(data_dir, Arc::new(launch.flavor), probe),
        runtime_temp: launch.runtime_temp,
    })
}

/// How a registry command was refused: bad input, or the catalog's v1 error (reason and message).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryRefusal {
    Invalid(String),
    /// The catalog's v1 error. Its `registry_unavailable` comes only from the index refresh
    /// (search, and prepare before it installs anything); see the catalog's `unavailable`.
    Failed(RegistryError),
    /// An answer (a prepared install included) that does not convert to the wire: wire
    /// `registry_unavailable` with [REGISTRY_SHAPE_MISMATCH]. It can follow an install, so the
    /// command dedupe replays it (P3-T).
    ShapeMismatch,
}

/// The index fetch behind a pointer: HTTPS in the host, a stand-in in tests.
pub struct DynFetch(pub Arc<dyn RegistryFetch>);

#[async_trait]
impl RegistryFetch for DynFetch {
    async fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        self.0.fetch(url).await
    }
}

/// Everything the host knows about registry agents: the catalog under the data dir, v1's runtime
/// coordinator and one factory per agent id (v1 builds one registry driver per instance; GOAT 2
/// shares the agent's factory between its instances, and each probe and session still runs as its
/// own instance). Cheap to clone.
#[derive(Clone)]
pub struct RegistrySource {
    pub(super) inner: Arc<SourceInner>,
}

pub(super) struct SourceInner {
    pub(super) catalog: AcpRegistryCatalog<DynFetch>,
    pub(super) data_dir: PathBuf,
    pub(super) coordinator: RuntimeCoordinator,
    agents: Mutex<HashMap<String, Arc<RegistryAgentEngine>>>,
    /// Per-instance [RegistrySettings] synced from `Providers` (source, commandPath, commandArgs,
    /// authMethodId, distribution, readMiniMaxCodeQuota).
    pub(super) instance_settings: Mutex<HashMap<String, RegistrySettings>>,
    /// The host environment agents run with (v1 `processEnvironment` in the sign-in binding).
    pub(super) host_environment: BTreeMap<String, String>,
    /// Where an env_var sign-in's values are kept: the instance's environment variables in the
    /// host's provider settings (v1 keeps them there). Set by the host.
    pub(super) environment_store: OnceLock<Arc<dyn SignInEnvironment>>,
    /// Where probe-derived usage readings (MiniMax Code quota) are forwarded to the host's
    /// providers state (`ServerProviderEntry.usage`). Set by the host.
    pub(super) usage_sink: OnceLock<Arc<dyn RegistryUsageSink>>,
    /// Where a session keeps command output its agent gets cut. Set by the host.
    pub(super) tool_output_sink: OnceLock<goat2_engine_api::output_cap::ToolOutputSink>,
    /// Whether GOAT controls this desktop now ([ComputerUseArbitration]). Set by the host.
    pub(super) desktop_control: OnceLock<DesktopControlProbe>,
    /// Shared HTTP transport for MiniMax Code quota reads (reqwest in production, mock in tests).
    pub(super) quota_http: Option<Arc<dyn QuotaHttp>>,
    /// Per-instance MiniMax quota readers so `KeepLast` / `SignedOut` tracks each instance's account.
    pub(super) quota_readers: Mutex<HashMap<String, Arc<MiniMaxCodeQuotaReader>>>,
    /// Instances with a completed detached probe or another batch of model options to read.
    pub(super) probe_done: tokio::sync::broadcast::Sender<String>,
    /// One forced index reload at a time ([SourceInner::reload_index]), holding the refresh
    /// requests ([goat2_engine_api::ProbeOptions::refresh]) whose reload finished: the other
    /// probes of those refreshes share it.
    index_reload: Arc<tokio::sync::Mutex<IndexReloads>>,
    /// Test seam: lets a test pause the index reload inside an invalidation.
    #[cfg(test)]
    pub(super) invalidation_gate: InvalidationGate,
}

/// Test seam of [SourceInner::reload_index]: before each agent's invalidation it tells
/// `entered` and waits for `gate`, which a test holds to pause the reload there.
#[cfg(test)]
#[derive(Default)]
pub(super) struct InvalidationGate {
    pub(super) entered: tokio::sync::Notify,
    pub(super) gate: tokio::sync::Mutex<()>,
}

#[cfg(test)]
impl InvalidationGate {
    async fn pass(&self) {
        self.entered.notify_one();
        drop(self.gate.lock().await);
    }
}

/// How many finished refresh requests [IndexReloads] remembers. Refreshes overlap only a few at
/// a time (one per `refresh_providers` command), so a probe of a refresh this many reloads
/// old is long gone; if one came, it would only reload once more.
const REMEMBERED_REFRESHES: usize = 64;

/// The refresh requests whose index reload finished, oldest first, at most
/// [REMEMBERED_REFRESHES].
#[derive(Default)]
struct IndexReloads {
    done: std::collections::VecDeque<u64>,
}

impl IndexReloads {
    fn finished(&self, refresh: u64) -> bool {
        self.done.contains(&refresh)
    }

    fn finish(&mut self, refresh: u64) {
        if self.done.len() == REMEMBERED_REFRESHES {
            self.done.pop_front();
        }
        self.done.push_back(refresh);
    }
}

/// Receives probe-computed usage readings (MiniMax Code quota) so they reach
/// `ServerProviderEntry.usage`, guarded by the pre-probe `usage_epoch`.
pub trait RegistryUsageSink: Send + Sync {
    fn usage_epoch(&self, instance_id: &str) -> u64;
    fn record(&self, epoch: u64, usage: goat2_contracts::ProviderUsageSnapshot);
    fn clear(&self, instance_id: &str, epoch: u64);
}

/// The instance environment variables a credentials sign-in keeps (the host's secrets file).
pub trait SignInEnvironment: Send + Sync {
    /// Keep `values` as instance `instance_id`'s environment variables and remember that a
    /// sign-in set these names.
    fn store(&self, instance_id: &str, values: BTreeMap<String, String>) -> Result<(), String>;
    /// Sign-out: remove every variable a sign-in of the instance set; returns their names.
    fn forget(&self, instance_id: &str) -> Result<Vec<String>, String>;
}

impl RegistrySource {
    /// v1's catalog layout under the data dir, on HTTPS transports.
    pub fn new(data_dir: &Path) -> Result<Self, String> {
        Ok(Self::with_transports(
            data_dir,
            CatalogOptions::under(data_dir),
            Arc::new(HttpsFetch::new()?),
            Arc::new(HttpsDownload::new()?),
            HostContext::current(),
        ))
    }

    /// [Self::new] with other transports, index URL, platform or environment (tests).
    pub fn with_transports(
        data_dir: &Path,
        options: CatalogOptions,
        fetch: Arc<dyn RegistryFetch>,
        download: Arc<dyn ArchiveDownload>,
        host: HostContext,
    ) -> Self {
        let host_environment = host.environment.clone();
        Self {
            inner: Arc::new(SourceInner {
                catalog: AcpRegistryCatalog::new(options, DynFetch(fetch), download, host),
                data_dir: data_dir.to_path_buf(),
                coordinator: RuntimeCoordinator::new(),
                agents: Mutex::new(HashMap::new()),
                instance_settings: Mutex::new(HashMap::new()),
                host_environment,
                environment_store: OnceLock::new(),
                usage_sink: OnceLock::new(),
                tool_output_sink: OnceLock::new(),
                desktop_control: OnceLock::new(),
                quota_http: ReqwestQuotaHttp::new()
                    .map(|http| Arc::new(http) as Arc<dyn QuotaHttp>),
                quota_readers: Mutex::new(HashMap::new()),
                probe_done: tokio::sync::broadcast::channel(64).0,
                index_reload: Arc::default(),
                #[cfg(test)]
                invalidation_gate: InvalidationGate::default(),
            }),
        }
    }

    /// Refresh these instances to collect a detached probe or Antigravity catalog
    /// result, or to continue a partial OMP model sweep.
    pub fn probe_changes(&self) -> impl futures_util::Stream<Item = String> + Send + 'static {
        let ids = |rx: tokio::sync::broadcast::Receiver<String>| {
            futures_util::stream::unfold(rx, |mut rx| async move {
                loop {
                    match rx.recv().await {
                        Ok(id) => return Some((id, rx)),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                    }
                }
            })
        };
        futures_util::stream::select(
            ids(self.inner.probe_done.subscribe()),
            ids(ANTIGRAVITY_CHANGES.subscribe()),
        )
    }

    /// Where env_var sign-ins keep their values (the host's provider secrets). Set once.
    pub fn set_environment_store(&self, store: Arc<dyn SignInEnvironment>) {
        let _ = self.inner.environment_store.set(store);
    }

    /// Where MiniMax Code quota readings from registry probes are published. Set once.
    pub fn set_usage_sink(&self, sink: Arc<dyn RegistryUsageSink>) {
        let _ = self.inner.usage_sink.set(sink);
    }

    /// Set once, before the first session: factories built earlier keep none.
    pub fn set_tool_output_sink(&self, sink: goat2_engine_api::output_cap::ToolOutputSink) {
        let _ = self.inner.tool_output_sink.set(sink);
    }

    /// How registry agents learn that GOAT controls this desktop, so that their own computer use does not act
    /// beside it unnoticed. Set once, before the first session: factories built earlier never ask.
    pub fn set_desktop_control_probe(&self, probe: DesktopControlProbe) {
        let _ = self.inner.desktop_control.set(probe);
    }

    /// v1 `server.searchAcpRegistry` (ws.ts:2062, AcpRegistrySupport.ts:1478-1529): compatible
    /// registry agents ranked for `query`, at most `limit` (v1's default without one).
    pub async fn search(
        &self,
        query: String,
        limit: Option<u32>,
    ) -> Result<goat2_contracts::AcpRegistrySearchResult, RegistryRefusal> {
        let mut input = AcpRegistrySearchInput {
            query,
            limit: limit.map(f64::from),
        };
        input.normalize().map_err(invalid)?;
        let found = self
            .inner
            .catalog
            .search(&input)
            .await
            .map_err(RegistryRefusal::Failed)?;
        to_contract(&found)
    }

    /// v1 `server.prepareAcpRegistryAgent` (ws.ts:2066, AcpRegistrySupport.ts:1531-1555): install
    /// the agent's compatible distribution from the latest index. The agent's next probe or session
    /// resolves it again, so a newer version is used.
    pub async fn prepare(
        &self,
        agent_id: String,
    ) -> Result<goat2_contracts::AcpRegistryPrepareResult, RegistryRefusal> {
        let mut input = AcpRegistryPrepareInput { agent_id };
        input.normalize().map_err(invalid)?;
        let prepared = self
            .inner
            .catalog
            .prepare(&input)
            .await
            .map_err(RegistryRefusal::Failed)?;
        let engine = lock(&self.inner.agents).get(&prepared.agent_id).cloned();
        if let Some(engine) = engine {
            engine.forget_resolved().await;
        }
        to_contract(&prepared)
    }

    /// v1 `server.uninstallAcpRegistryManagedBinary` (ws.ts:2074, AcpRegistrySupport.ts:1867-1957):
    /// remove the agent's downloaded binary, unless an instance still uses it (every instance synced
    /// from `Providers`; a deleted one is gone from them) or it was prepared in the last 30 seconds.
    pub async fn uninstall_managed_binary(
        &self,
        agent_id: String,
    ) -> Result<goat2_contracts::AcpRegistryManagedBinaryUninstallResult, RegistryRefusal> {
        let mut input = AcpRegistryPrepareInput { agent_id };
        input.normalize().map_err(invalid)?;
        let configured: Vec<RegistrySettings> = lock(&self.inner.instance_settings)
            .values()
            .cloned()
            .collect();
        let done = self
            .inner
            .catalog
            .uninstall_managed_binary(&input, &configured)
            .await
            .map_err(RegistryRefusal::Failed)?;
        Ok(goat2_contracts::AcpRegistryManagedBinaryUninstallResult {
            agent_id: done.agent_id,
            removed: done.removed,
        })
    }

    /// v1 `server.acceptAcpRegistryUrlAuth` (ws.ts:2082, AcpRegistryRuntimeCoordinator.ts:367-376):
    /// consent to the instance's pending sign-in if `elicitation_id` is still the one waiting.
    pub fn accept_url_auth(&self, instance_id: &str, elicitation_id: &str) -> bool {
        let mut input = AcpRegistryAcceptUrlAuthInput {
            instance_id: instance_id.to_owned(),
            elicitation_id: elicitation_id.to_owned(),
        };
        input.normalize().is_ok() && self.inner.coordinator.accept_url_authentication(&input)
    }

    /// The instance's sign-in waiting for consent (v1 driver.ts:306-309 puts it on the snapshot).
    pub fn url_auth_action(
        &self,
        instance_id: &str,
    ) -> Option<goat2_contracts::AcpRegistryUrlAuthAction> {
        let action = self.inner.coordinator.url_auth_action(instance_id)?;
        to_contract(&action).ok()
    }

    /// Instance ids whose pending sign-in changed (v1 driver.ts:756-765 republishes on each).
    pub fn url_auth_changes(&self) -> impl futures_util::Stream<Item = String> + Send + 'static {
        self.inner.coordinator.url_auth_changes()
    }

    /// The factory of registry agent `agent_id`, one per agent and kept for the host's life.
    pub fn factory(&self, agent_id: &str) -> Arc<RegistryAgentEngine> {
        let local = LocalPreset::find(agent_id).is_some();
        // Only a well-formed id gets a cached factory (v1 `agentId`, acpRegistry.ts): anything
        // else gets a throwaway one whose probe reports it, and never grows the cache.
        if !valid_agent_id(agent_id) {
            return RegistryAgentEngine::new(agent_id, local, Arc::downgrade(&self.inner));
        }
        lock(&self.inner.agents)
            .entry(agent_id.to_owned())
            .or_insert_with(|| {
                RegistryAgentEngine::new(agent_id, local, Arc::downgrade(&self.inner))
            })
            .clone()
    }

    /// Record or update an `acpRegistry` instance's effective [RegistrySettings].
    pub fn sync_instance_settings(
        &self,
        instance_id: &str,
        agent_id: Option<&str>,
        config: &BTreeMap<String, String>,
    ) -> RegistrySettings {
        let settings = registry_agent_settings_from_config(agent_id, config);
        let previous =
            lock(&self.inner.instance_settings).insert(instance_id.to_owned(), settings.clone());
        if previous.as_ref() != Some(&settings) {
            let agents = lock(&self.inner.agents);
            for key in previous
                .iter()
                .chain(std::iter::once(&settings))
                .map(|s| engine_cache_key(instance_id, s))
            {
                if let Some(engine) = agents.get(&key) {
                    engine.clear_instance_methods(instance_id);
                }
            }
        }
        settings
    }

    /// The engine for one `acpRegistry` instance (registry agent, local preset, or custom local
    /// command). Local instances get their own engine keyed by `local:<instanceId>` so distinct
    /// local commands never collide.
    pub fn factory_for_instance(
        &self,
        instance_id: &str,
        agent_id: Option<&str>,
        config: &BTreeMap<String, String>,
    ) -> Option<Arc<RegistryAgentEngine>> {
        let settings = self.sync_instance_settings(instance_id, agent_id, config);
        if settings.source == Source::Local {
            let key = engine_cache_key(instance_id, &settings);
            let label = if !settings.agent_id.is_empty() {
                settings.agent_id.as_str()
            } else {
                settings.command_path.as_str()
            };
            return Some(
                lock(&self.inner.agents)
                    .entry(key)
                    .or_insert_with(|| {
                        RegistryAgentEngine::new(label, true, Arc::downgrade(&self.inner))
                    })
                    .clone(),
            );
        }
        let id = agent_id.filter(|a| !a.is_empty())?;
        Some(self.factory(id))
    }

    /// The setup flags of instance `instance_id` of agent `agent_id` from its latest probe.
    pub fn instance_setup(&self, agent_id: &str, instance_id: &str) -> ProviderSetup {
        self.factory(agent_id).instance_setup(instance_id)
    }
}

fn engine_cache_key(instance_id: &str, settings: &RegistrySettings) -> String {
    if settings.source == Source::Local {
        format!("local:{instance_id}")
    } else {
        settings.agent_id.clone()
    }
}

/// Convert MiniMax Code quota windows from `probe_minimax` into a wire-safe
/// [goat2_contracts::ProviderUsageSnapshot] for `ServerProviderEntry.usage`.
pub(super) fn minimax_usage_snapshot(
    instance_id: &goat2_contracts::ProviderInstanceId,
    limits: UsageLimits,
) -> goat2_contracts::ProviderUsageSnapshot {
    use goat2_contracts::{ProviderUsageSnapshot, ProviderUsageWindow, UsageWindowKind};
    let windows = limits
        .windows
        .into_iter()
        .map(|w| ProviderUsageWindow {
            id: w.id,
            kind: match w.kind.as_str() {
                "session" => UsageWindowKind::Session,
                "weekly" => UsageWindowKind::Weekly,
                "monthly" => UsageWindowKind::Monthly,
                "other" => UsageWindowKind::Other,
                other => UsageWindowKind::Unknown(other.to_owned()),
            },
            label: w.label,
            model_ids: None,
            used_percent: w.used_percent,
            resets_at: w.resets_at,
            window_duration_mins: Some(u64::from(w.window_duration_mins)),
            exhausted: None,
            observed_at: Some(limits.checked_at.clone()),
        })
        .collect();
    ProviderUsageSnapshot {
        provider_instance_id: instance_id.clone(),
        account_id: None,
        checked_at: limits.checked_at,
        windows,
        status: None,
        status_detail: None,
        credits: None,
        reset_credits: None,
    }
}

/// v1 `AcpRegistryAgentId` (contracts acpRegistry.ts): lowercase letters, digits, `.`, `_`, `-`,
/// starting with a letter or digit, at most 128 characters, nothing to trim.
pub fn valid_agent_id(agent_id: &str) -> bool {
    let mut checked = agent_id.to_owned();
    goat2_engine_acp::registry::contracts::check_agent_id(&mut checked).is_ok()
        && checked == agent_id
}

impl crate::providers::RegistryAgents for RegistrySource {
    fn factory(&self, agent_id: &str) -> Arc<dyn EngineFactory> {
        RegistrySource::factory(self, agent_id)
    }
    fn valid_agent_id(&self, agent_id: &str) -> bool {
        valid_agent_id(agent_id)
    }
    fn url_auth_action(
        &self,
        instance_id: &str,
    ) -> Option<goat2_contracts::AcpRegistryUrlAuthAction> {
        RegistrySource::url_auth_action(self, instance_id)
    }
    fn setup(&self, agent_id: &str, instance_id: &str) -> ProviderSetup {
        RegistrySource::instance_setup(self, agent_id, instance_id)
    }
    fn clear_setup(&self, agent_id: &str, instance_id: &str) {
        RegistrySource::factory(self, agent_id).clear_instance_setup(instance_id);
    }
    fn factory_for_instance(
        &self,
        instance: &crate::providers::ProviderInstance,
    ) -> Option<Arc<dyn EngineFactory>> {
        RegistrySource::factory_for_instance(
            self,
            &instance.instance_id,
            instance.acp_agent_id.as_deref(),
            &instance.config,
        )
        .map(|engine| engine as Arc<dyn EngineFactory>)
    }
    fn installed_command<'a>(
        &'a self,
        instance: &'a crate::providers::ProviderInstance,
    ) -> crate::providers::InstalledCommand<'a> {
        Box::pin(async move {
            let settings = registry_agent_settings_from_config(
                instance.acp_agent_id.as_deref(),
                &instance.config,
            );
            let options = goat2_engine_acp::registry::catalog::ResolveOptions {
                allow_install: false,
                spawn_environment: None,
            };
            let source = &self.inner;
            let resolved = (source.catalog)
                .resolve(&settings, &source.data_dir, None, &options)
                .await
                .map_err(|error| error.to_operation_error().message)?;
            // Only what the agent's distribution adds to the host's own variables.
            let host = &source.catalog.installer().host_environment;
            let added = |(name, value): &(String, String)| host.get(name) != Some(value);
            Ok(crate::engine::LaunchSpec {
                binary: Some(resolved.spawn.command),
                args: resolved.spawn.args,
                env: resolved.spawn.env.into_iter().filter(added).collect(),
            })
        })
    }
    fn sync_instance(&self, instance: &crate::providers::ProviderInstance) {
        self.sync_instance_settings(
            &instance.instance_id,
            instance.acp_agent_id.as_deref(),
            &instance.config,
        );
    }
    fn setup_for_instance(&self, instance: &crate::providers::ProviderInstance) -> ProviderSetup {
        self.factory_for_instance(
            &instance.instance_id,
            instance.acp_agent_id.as_deref(),
            &instance.config,
        )
        .map(|engine| engine.instance_setup(&instance.instance_id))
        .unwrap_or_else(not_set_up)
    }
    fn clear_setup_for_instance(&self, instance: &crate::providers::ProviderInstance) {
        if let Some(engine) = self.factory_for_instance(
            &instance.instance_id,
            instance.acp_agent_id.as_deref(),
            &instance.config,
        ) {
            engine.clear_instance_setup(&instance.instance_id);
        }
    }
    fn remove_instance(&self, instance: &crate::providers::ProviderInstance) {
        // Look up existing engine entries without calling `factory_for_instance`, which would
        // re-insert into `instance_settings` and `agents`.
        let local_key = format!("local:{}", instance.instance_id);
        let shared_key = instance
            .acp_agent_id
            .as_deref()
            .filter(|a| !a.is_empty())
            .map(str::to_owned);
        let engines: Vec<Arc<RegistryAgentEngine>> = {
            let mut agents = lock(&self.inner.agents);
            let mut found = Vec::new();
            if let Some(local) = agents.remove(&local_key) {
                found.push(local);
            }
            if let Some(ref key) = shared_key
                && let Some(shared) = agents.get(key)
            {
                found.push(Arc::clone(shared));
            }
            found
        };
        for engine in engines {
            engine.clear_deleted_instance(&instance.instance_id);
        }
        lock(&self.inner.instance_settings).remove(&instance.instance_id);
        lock(&self.inner.quota_readers).remove(&instance.instance_id);
    }
}

fn invalid(error: goat2_engine_acp::registry::schema::SchemaError) -> RegistryRefusal {
    RegistryRefusal::Invalid(if error.path.is_empty() {
        error.message
    } else {
        format!("{}: {}", error.path.join("."), error.message)
    })
}

/// The message of [RegistryRefusal::ShapeMismatch].
pub const REGISTRY_SHAPE_MISMATCH: &str = "The ACP Registry answer does not fit the GOAT 2 wire.";

/// The crate's v1 shapes as the wire's (same JSON).
fn to_contract<T: serde::Serialize, U: serde::de::DeserializeOwned>(
    value: &T,
) -> Result<U, RegistryRefusal> {
    serde_json::to_value(value)
        .and_then(serde_json::from_value)
        .map_err(|_| RegistryRefusal::ShapeMismatch)
}

impl SourceInner {
    /// v1 `invalidateCaches` -> `catalog.invalidateIndex()` (driver.ts:842-853), then the
    /// index refresh v1's probe path runs before inspecting (driver.ts:432-439): drop the
    /// index's freshness and fetch it again, so a model refresh sees a changed index (GOAT 2's
    /// probe has no periodic index refresh; without this the cached index would stay). The
    /// probes of one refresh (`refresh`, [goat2_engine_api::ProbeOptions::refresh]) share one
    /// reload, whether a probe waited behind it or came after it ended; a later refresh reloads
    /// again. Refreshes may overlap (A, B, A): every finished refresh is remembered
    /// ([IndexReloads]), so each one fetches once. (Comparing a reload count read before the
    /// lock could not tell them apart: when the first probe's reload ended without yielding, the
    /// next probe of the same refresh fetched again.) A failed fetch keeps the cached index (v1
    /// ignores it there). When the index changed, every agent's resolved launch is dropped, as
    /// after a prepare.
    ///
    /// The reload runs in its own task holding the reload lock, and marks its refresh finished
    /// only after the last invalidation: a probe cancelled while it waits leaves the reload
    /// running, and the next probe of that refresh waits for it instead of skipping the
    /// invalidations it had not reached.
    pub(super) async fn reload_index(self: &Arc<Self>, refresh: Option<u64>) {
        let reloads = Arc::clone(&self.index_reload).lock_owned().await;
        if refresh.is_some_and(|refresh| reloads.finished(refresh)) {
            return;
        }
        let source = Arc::clone(self);
        let reload = tokio::spawn(async move {
            let mut reloads = reloads;
            source.catalog.invalidate_index().await;
            // A failed fetch is not shown, as in v1 at 916b5ccc1b2: the probe path drops the
            // error of its refreshIndex (driver.ts:433-438 Effect.ignore; :575-580 orElseSucceed
            // false), and the row keeps what the cached index says.
            let changed = source
                .catalog
                .refresh_index(None, None)
                .await
                .unwrap_or(false);
            if changed {
                let agents: Vec<_> = lock(&source.agents).values().cloned().collect();
                for agent in agents {
                    #[cfg(test)]
                    source.invalidation_gate.pass().await;
                    agent.forget_resolved().await;
                }
            }
            if let Some(refresh) = refresh {
                reloads.finish(refresh);
            }
        });
        if let Err(error) = reload.await
            && error.is_panic()
        {
            std::panic::resume_unwind(error.into_panic());
        }
    }
}
