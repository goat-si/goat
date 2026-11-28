//! ACP driver wiring: Grok, fx and Antigravity, plus the ACP registry catalog.
//!
//! `goat2-engine-acp` (lane P2-B) owns the drivers. The host supplies what they cannot see: the
//! programs (`GOAT2_GROK_BIN`, `GOAT2_FX_BIN`, `GOAT2_ANTIGRAVITY_BIN`), GOAT 2's own Antigravity
//! profile under the data dir, an attachment's saved file in the thread folder and GOAT's stdio MCP
//! bridge (`goat2-acp-mcp-bridge` beside the `goat2-host` executable, where lane G bundles it in
//! `Contents/Resources/bin`, or `GOAT2_ACP_MCP_BRIDGE`; found by the driver's
//! `McpBridgeCommand::locate` when a factory is built). Registry agents (v1 driver `acpRegistry`)
//! come from one [RegistrySource]: the catalog (search, prepare), the runtime coordinator (URL
//! sign-ins waiting for consent) and one factory per agent id, resolved through
//! [registry_agent_factory] when an instance of that agent first probes or starts.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use async_trait::async_trait;
use goat2_contracts::{ProviderCapabilities, ProviderProbeResult};
use goat2_engine_acp::agents::antigravity::{
    Antigravity, AntigravityInstallation, AntigravityLaunch, RUNTIME_PROGRAM,
};
use goat2_engine_acp::agents::antigravity_auth::{
    AntigravityAuthConfig, AntigravityProfile, browser_command, instance_directories,
};
use goat2_engine_acp::agents::fx::Fx;
use goat2_engine_acp::agents::grok::Grok;
use goat2_engine_acp::probe::ProbeConfig;
use goat2_engine_acp::probe::antigravity::resolve_antigravity_executable;
use goat2_engine_acp::probe::registry::{Inspection as ProbeInspection, checked_registry_snapshot};
use goat2_engine_acp::probe::support::resolve_executable;
use goat2_engine_acp::registry::catalog::{Inspection, LaunchKind};
use goat2_engine_acp::registry::contracts::{
    AcpRegistryAcceptUrlAuthInput, AcpRegistryOperationErrorReason, AcpRegistryPrepareInput,
    AcpRegistrySearchInput, Contract,
};
use goat2_engine_acp::registry::coordinator::RuntimeCoordinator;
use goat2_engine_acp::registry::index::cache::{HttpsFetch, RegistryFetch};
use goat2_engine_acp::registry::runtime_temp::RuntimeTempLease;
use goat2_engine_acp::registry::{
    AcpRegistryCatalog, ArchiveDownload, CatalogOptions, HostContext, HttpsDownload,
    RegistryAgentFlavor, RegistryError, RegistrySettings,
};
use goat2_engine_acp::{AcpEngineFactory, AcpFlavor, AttachmentResolver, LaunchCommand};
use goat2_engine_api::{
    EngineError, EngineFactory, EngineHandle, LaunchSpec, ProviderTarget, SessionSpec,
};

/// v1 ProviderDriverKind slugs, as each flavor names its driver.
pub const GROK: &str = "grok";
pub const FX: &str = "fx";
pub const ANTIGRAVITY: &str = "antigravity";
/// v1 `ProviderDriverKind` of every registry agent; the instance's `acpAgentId` names the agent.
pub const ACP_REGISTRY: &str = "acpRegistry";

/// The three ACP drivers GOAT 2 registers beside Codex and Claude, keyed by driver kind.
pub fn acp_factories(
    data_dir: &Path,
    grok_bin: Option<&Path>,
    fx_bin: Option<&Path>,
    antigravity_bin: Option<&Path>,
) -> Vec<(String, AcpEngineFactory)> {
    [
        grok_factory(data_dir, grok_bin),
        fx_factory(data_dir, fx_bin),
        antigravity_factory(data_dir, antigravity_bin),
    ]
    .into_iter()
    .map(|factory| (factory.flavor().driver().to_owned(), factory))
    .collect()
}

/// Grok: `grok` on PATH unless `GOAT2_GROK_BIN` names the program (v1 `GrokSettings.binaryPath`).
/// Grok keeps its own login (`GROK_HOME`); v1 has no GOAT-owned Grok home.
pub fn grok_factory(data_dir: &Path, grok_bin: Option<&Path>) -> AcpEngineFactory {
    let flavor = Grok {
        binary_path: grok_bin.map(Path::to_path_buf),
        ..Grok::default()
    };
    host_factory(data_dir, Arc::new(flavor), ProbeConfig::default())
}

/// fx: `fx` on PATH unless `GOAT2_FX_BIN` names the program (v1 `FxSettings.binaryPath`). Every
/// instance shares fx's own login, as in v1.
pub fn fx_factory(data_dir: &Path, fx_bin: Option<&Path>) -> AcpEngineFactory {
    let flavor = Fx {
        binary_path: fx_bin.map(|bin| bin.to_string_lossy().into_owned()),
        ..Fx::default()
    };
    host_factory(data_dir, Arc::new(flavor), ProbeConfig::default())
}

/// GOAT 2's Antigravity profile for the default instance: v1's per-instance layout
/// (`<dataDir>/providers/antigravity/<sha256(instanceId)>`, mode 0700), so GOAT 2 never signs in
/// with or writes the person's own `~/.gemini`. A second instance's profile lives in its own home
/// (`ProviderTarget.home`; the driver's `with_home`).
pub fn antigravity_profile(data_dir: &Path) -> PathBuf {
    instance_directories(data_dir, ANTIGRAVITY).profile
}

/// Antigravity: the runtime resolved as the driver's own probe resolves it (`GOAT2_ANTIGRAVITY_BIN`,
/// else the ACP runtime and then `agy` on the host's PATH; v1 `AntigravityInstallation.resolve`
/// without managed releases), signed in with a Google account (v1's default method) through
/// GOAT 2's own profile. When nothing resolves at host start the probe reports why, and a session
/// tries `agy` (or the configured program) with the same profile; it never runs without it.
pub fn antigravity_factory(data_dir: &Path, antigravity_bin: Option<&Path>) -> AcpEngineFactory {
    let dirs = instance_directories(data_dir, ANTIGRAVITY);
    let auth = AntigravityAuthConfig::default();
    let env = host_environment();
    let executable =
        match resolve_antigravity_executable(antigravity_bin, Path::new(RUNTIME_PROGRAM), &env) {
            Ok(executable) => executable,
            Err(detail) => {
                // The detail is one of the driver's fixed messages: no path.
                tracing::info!(detail, "Antigravity runtime not resolved at host start");
                antigravity_bin.map_or_else(|| PathBuf::from("agy"), Path::to_path_buf)
            }
        };
    let profile = AntigravityProfile::new(&dirs.profile, sign_in_browser_command(&env));
    private_dir(&dirs.profile);
    private_dir(&dirs.runtime_temp);
    if let Err(message) = profile.prepare(&auth) {
        // A fixed message: the profile path stays out of the log.
        tracing::warn!(message, "Antigravity profile not prepared");
    }
    let flavor = Antigravity {
        auth,
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(executable),
            profile,
            runtime_temp_directory: Some(dirs.runtime_temp),
            base_env: None,
        }),
        ..Antigravity::default()
    };
    // The probe checks the configured program itself, so a wrong `GOAT2_ANTIGRAVITY_BIN` shows
    // v1's custom-executable message.
    let probe = ProbeConfig {
        launch: antigravity_bin.map(|bin| LaunchSpec {
            binary: Some(bin.to_path_buf()),
            ..LaunchSpec::default()
        }),
        ..ProbeConfig::default()
    };
    host_factory(data_dir, Arc::new(flavor), probe)
}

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

/// v1 settings for a registry agent named by `acpAgentId` (every other field at v1's default).
pub fn registry_agent_settings(agent_id: &str) -> RegistrySettings {
    RegistrySettings {
        agent_id: agent_id.to_owned(),
        ..RegistrySettings::default()
    }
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
        registry_version: launch.resolved.agent.as_ref().map(|a| a.version.clone()),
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
    Failed(RegistryError),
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
    inner: Arc<SourceInner>,
}

struct SourceInner {
    catalog: AcpRegistryCatalog<DynFetch>,
    data_dir: PathBuf,
    coordinator: RuntimeCoordinator,
    agents: Mutex<HashMap<String, Arc<RegistryAgentEngine>>>,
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
        Self {
            inner: Arc::new(SourceInner {
                catalog: AcpRegistryCatalog::new(options, DynFetch(fetch), download, host),
                data_dir: data_dir.to_path_buf(),
                coordinator: RuntimeCoordinator::new(),
                agents: Mutex::new(HashMap::new()),
            }),
        }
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
        lock(&self.inner.agents)
            .entry(agent_id.to_owned())
            .or_insert_with(|| {
                Arc::new(RegistryAgentEngine::new(
                    agent_id,
                    Arc::downgrade(&self.inner),
                ))
            })
            .clone()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl crate::providers::RegistryAgents for RegistrySource {
    fn factory(&self, agent_id: &str) -> Arc<dyn EngineFactory> {
        RegistrySource::factory(self, agent_id)
    }
    fn url_auth_action(
        &self,
        instance_id: &str,
    ) -> Option<goat2_contracts::AcpRegistryUrlAuthAction> {
        RegistrySource::url_auth_action(self, instance_id)
    }
}

fn invalid(error: goat2_engine_acp::registry::schema::SchemaError) -> RegistryRefusal {
    RegistryRefusal::Invalid(if error.path.is_empty() {
        error.message
    } else {
        format!("{}: {}", error.path.join("."), error.message)
    })
}

/// The crate's v1 shapes as the wire's (same JSON).
fn to_contract<T: serde::Serialize, U: serde::de::DeserializeOwned>(
    value: &T,
) -> Result<U, RegistryRefusal> {
    serde_json::to_value(value)
        .and_then(serde_json::from_value)
        .map_err(|_| {
            RegistryRefusal::Failed(RegistryError::new(
                AcpRegistryOperationErrorReason::RegistryUnavailable,
                "The ACP Registry answer does not fit the GOAT 2 wire.",
            ))
        })
}

/// One registry agent as a provider driver (v1 `acpRegistry` driver with `agentId`). Its launch
/// is resolved through the catalog when it is first needed: a probe never installs (v1
/// driver.ts:458-460 `allowInstall: false`), a session installs what is missing (v1 adapter.ts:350-361).
pub struct RegistryAgentEngine {
    agent_id: String,
    source: Weak<SourceInner>,
    capabilities: ProviderCapabilities,
    resolved: tokio::sync::Mutex<Option<RegistryAgentFactory>>,
    /// Launches replaced by a newer prepare: their temp folders stay leased while sessions started
    /// from them may still run.
    retired: Mutex<Vec<RegistryAgentFactory>>,
}

impl RegistryAgentEngine {
    fn new(agent_id: &str, source: Weak<SourceInner>) -> Self {
        // The agent's flavor flags (v1 adapter.ts:274-282 reads only the agent id for these).
        let capabilities = RegistryAgentFlavor::new(
            agent_id,
            LaunchCommand::new(agent_id, Vec::<String>::new()),
            false,
        )
        .capabilities();
        Self {
            agent_id: agent_id.to_owned(),
            source,
            capabilities,
            resolved: tokio::sync::Mutex::new(None),
            retired: Mutex::new(Vec::new()),
        }
    }

    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }

    fn source(&self) -> Result<Arc<SourceInner>, EngineError> {
        self.source
            .upgrade()
            .ok_or_else(|| EngineError::Unavailable("the ACP registry has stopped".into()))
    }

    async fn resolve(
        &self,
        source: &SourceInner,
        allow_install: bool,
    ) -> Result<AcpEngineFactory, RegistryError> {
        let mut resolved = self.resolved.lock().await;
        if let Some(built) = resolved.as_ref() {
            return Ok(built.factory.clone());
        }
        let built = registry_agent_factory(
            &source.catalog,
            &source.data_dir,
            &registry_agent_settings(&self.agent_id),
            &source.data_dir,
            allow_install,
        )
        .await?;
        let factory = built.factory.clone();
        *resolved = Some(built);
        Ok(factory)
    }

    async fn forget_resolved(&self) {
        if let Some(old) = self.resolved.lock().await.take() {
            lock(&self.retired).push(old);
        }
    }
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
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        let source = self.source()?;
        let factory = self
            .resolve(&source, true)
            .await
            .map_err(|e| EngineError::StartFailed(e.detail))?;
        factory.start(spec).await
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities.clone()
    }

    /// v1 `checkAcpRegistryProviderStatus` (driverSnapshots.ts:207-277): inspect without
    /// installing; only a ready agent is probed, with its URL sign-in held by the coordinator for
    /// this instance (probe.ts:466-487).
    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        let source = self.source()?;
        let settings = registry_agent_settings(&self.agent_id);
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
        match source.catalog.inspect(&settings, None).await {
            Err(error) => {
                return Ok(snapshot(&ProbeInspection::Failed {
                    message: format!("Could not inspect ACP Registry agent: {}", error.detail),
                }));
            }
            Ok(inspection) => {
                if let Some(not_ready) = probe_inspection(inspection) {
                    return Ok(snapshot(&not_ready));
                }
            }
        }
        let factory = match self.resolve(&source, false).await {
            Ok(factory) => factory,
            Err(error) => {
                return Ok(snapshot(&ProbeInspection::Failed {
                    message: format!("Could not inspect ACP Registry agent: {}", error.detail),
                }));
            }
        };
        let waiting = Arc::downgrade(&source);
        let instance_id = target.instance_id.as_str().to_owned();
        let factory = factory.with_url_auth(Arc::new(move |action| {
            let waiting = waiting.clone();
            let instance_id = instance_id.clone();
            Box::pin(async move {
                match waiting.upgrade() {
                    Some(source) => {
                        source
                            .coordinator
                            .request_url_authentication(&instance_id, action)
                            .await
                    }
                    None => false,
                }
            })
        }));
        factory.probe_instance(target).await
    }
}

/// Every ACP factory the host builds: the flavor, its probe settings and the attachment lookup
/// (only saved `blobs/<name>` files of the thread). `AcpEngineFactory::new` locates the MCP bridge.
fn host_factory(
    data_dir: &Path,
    flavor: Arc<dyn AcpFlavor>,
    probe: ProbeConfig,
) -> AcpEngineFactory {
    AcpEngineFactory::new(flavor)
        .with_attachment_resolver(attachment_resolver(data_dir))
        .with_probe_config(probe)
}

fn attachment_resolver(data_dir: &Path) -> AttachmentResolver {
    let threads = data_dir.join("threads");
    Arc::new(move |thread_id, attachment| {
        super::codex::attachment_path(&threads, thread_id, attachment)
    })
}

/// The host's environment as the driver's lookups read it (names and values that are UTF-8).
fn host_environment() -> BTreeMap<String, String> {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

/// v1 suppresses Antigravity's browser during sign-in with a Node helper that prints the URL for
/// GOAT (antigravityAuthSupport.ts:382-396, there Electron-as-Node). GOAT 2's host is not Node:
/// `node` on the host's PATH runs the helper. Without it the variable is empty and the runtime opens
/// the sign-in page in the system browser itself.
fn sign_in_browser_command(env: &BTreeMap<String, String>) -> String {
    resolve_executable(Path::new("node"), None, env)
        .and_then(|node| browser_command(&node.to_string_lossy(), cfg!(windows)).ok())
        .unwrap_or_default()
}

/// Created private before a runtime writes credentials into it; a failure only loses the mode
/// here (the profile preparation reports a folder it cannot create).
fn private_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let _ = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir);
    }
    #[cfg(not(unix))]
    let _ = std::fs::create_dir_all(dir);
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{BlobRef, ChatAttachment, ChatAttachmentType, ThreadId};
    use goat2_engine_api::EngineFactory;

    fn attachment(path: &str) -> ChatAttachment {
        ChatAttachment {
            kind: ChatAttachmentType::Image,
            id: "a".into(),
            name: "a.png".into(),
            mime_type: "image/png".into(),
            size_bytes: 1,
            blob: Some(BlobRef {
                path: path.into(),
                size_bytes: 1,
            }),
        }
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn antigravity_runs_in_goat2s_own_profile() {
        let dir = tempfile::tempdir().unwrap();
        let factory = antigravity_factory(dir.path(), Some(Path::new("/goat2-no/agy")));
        let profile = antigravity_profile(dir.path());
        assert!(profile.starts_with(dir.path().join("providers/antigravity")));
        let settings = std::fs::read_to_string(profile.join("antigravity-acp/settings.json"))
            .expect("the profile names the sign-in method");
        assert!(settings.contains("oauth-personal"), "{settings}");
        #[cfg(unix)]
        assert_eq!(mode(&profile), 0o700);
        // The configured program reaches the probe as the instance's binary.
        assert_eq!(
            factory
                .probe_config()
                .launch
                .as_ref()
                .and_then(|l| l.binary.clone()),
            Some(PathBuf::from("/goat2-no/agy"))
        );
        assert!(
            antigravity_factory(dir.path(), None)
                .probe_config()
                .launch
                .is_none()
        );
    }

    #[tokio::test]
    async fn the_configured_programs_reach_the_probes() {
        let dir = tempfile::tempdir().unwrap();
        let missing = |driver: &str| PathBuf::from(format!("/goat2-no/{driver}"));
        for (driver, factory) in acp_factories(
            dir.path(),
            Some(&missing(GROK)),
            Some(&missing(FX)),
            Some(&missing("agy")),
        ) {
            let result = factory.probe().await.unwrap();
            assert!(!result.installed, "{driver}: {result:?}");
        }
    }

    #[test]
    fn attachments_resolve_only_to_saved_blobs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("threads/t1/blobs")).unwrap();
        std::fs::write(dir.path().join("threads/t1/blobs/a.png"), b"png").unwrap();
        let resolve = attachment_resolver(dir.path());
        let t1 = ThreadId::new("t1");
        assert_eq!(
            resolve(&t1, &attachment("blobs/a.png")),
            Some(dir.path().join("threads/t1/blobs/a.png"))
        );
        assert_eq!(resolve(&t1, &attachment("../secret")), None);
    }

    /// A local registry agent resolves through the catalog without the network.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_registry_agent_factory_is_built_from_the_catalog() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let agent = dir.path().join("my-agent");
        std::fs::write(&agent, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
        let catalog = registry_catalog(dir.path()).unwrap();
        let settings = RegistrySettings {
            source: goat2_engine_acp::registry::settings::Source::Local,
            command_path: agent.to_string_lossy().into_owned(),
            ..RegistrySettings::default()
        };
        let built = registry_agent_factory(&catalog, dir.path(), &settings, dir.path(), false)
            .await
            .unwrap();
        assert_eq!(built.factory.flavor().driver(), "acpRegistry");
        assert_eq!(
            built.factory.capabilities(),
            built.factory.flavor().capabilities()
        );
        assert_eq!(
            built.factory.probe_config().registry.as_ref(),
            Some(&settings)
        );
        assert_eq!(registry_agent_settings("devin").agent_id, "devin");
    }
}
