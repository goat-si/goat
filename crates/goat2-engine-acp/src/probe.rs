//! Provider probes: install, version, sign-in state and models for one ACP provider instance,
//! without starting a thread. v1 (goat-si/goat 916b5ccc1b2):
//! - `packages/provider-acp-registry/src/server/probe.ts` (probe session: no sign-in, advertised
//!   models and commands, `session/delete` when advertised) and `probeFingerprint.ts`
//! - `packages/provider-acp-registry/src/server/driverSnapshots.ts` / `snapshotReadiness.ts`
//!   (registry agents, [registry])
//! - `packages/provider-grok/src/server/status.ts` ([grok]), `packages/provider-fx/src/server/status.ts`
//!   ([fx]), `apps/server/src/provider/AntigravityProvider.ts` ([antigravity])
//!
//! [crate::engine::AcpEngineFactory]'s `EngineFactory::probe` dispatches on the flavor's driver
//! kind, as v1 runs one status check per driver.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use goat2_contracts::ProviderProbeResult;
use goat2_engine_api::LaunchSpec;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::registry::settings::{CustomModelSetting as CustomModel, RegistrySettings};

#[path = "probe_antigravity.rs"]
pub mod antigravity;
#[path = "probe_aside.rs"]
pub mod aside;
#[path = "probe_fx.rs"]
pub mod fx;
#[path = "probe_grok.rs"]
pub mod grok;
#[path = "probe_minimax.rs"]
pub mod minimax;
#[path = "probe_models.rs"]
pub mod models;
#[path = "probe_registry.rs"]
pub mod registry;
#[path = "probe_support.rs"]
pub mod support;

/// Hash the environment and spawn descriptor for a probe cache key.
///
/// Adapted from v1 `packages/provider-acp-registry/src/server/probeFingerprint.ts:9-20`:
/// sort the environment by name, encode it with the spawn descriptor, then SHA-256.
/// The fingerprint must be treated as sensitive: it depends on environment values.
pub fn probe_fingerprint(environment: &BTreeMap<String, String>, spawn: &Value) -> String {
    #[derive(Serialize)]
    struct Input<'a> {
        environment: Vec<(&'a String, &'a String)>,
        spawn: &'a Value,
    }
    let bytes = serde_json::to_vec(&Input {
        environment: environment.iter().collect(),
        spawn,
    })
    .expect("strings and JSON values are serializable");
    format!("{:x}", Sha256::digest(bytes))
}

/// v1 probe.ts:72-77.
pub const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
pub const COMMAND_ADVERTISEMENT_GRACE: std::time::Duration = std::time::Duration::from_millis(500);
pub const MODEL_ADVERTISEMENT_GRACE: std::time::Duration = std::time::Duration::from_secs(5);
pub const PROBE_SESSION_DELETE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// What a probe knows about the provider instance beyond its flavor: v1's per-driver settings
/// (`GrokSettings`, `FxSettings`, `AntigravitySettings`, `AcpRegistrySettings`) and the instance
/// environment. The host sets it with [crate::engine::AcpEngineFactory::with_probe_config].
#[derive(Debug, Clone)]
pub struct ProbeConfig {
    /// v1 settings `enabled`: a disabled instance reports `disabled` without running anything.
    pub enabled: bool,
    /// Where probe commands and sessions run (v1 `host.paths.cwd` for registry agents,
    /// `safeProcessCwd()` for CLI checks). None: the host process's working directory.
    pub cwd: Option<PathBuf>,
    /// The instance's executable, arguments and environment (v1 `binaryPath`, `commandArgs` and
    /// the instance environment), applied over the flavor's command as `SessionSpec.launch` is.
    pub launch: Option<LaunchSpec>,
    /// v1 `customModels`.
    pub custom_models: Vec<CustomModel>,
    /// v1 `AcpRegistrySettings` for registry and local ACP agents (source, `authMethodId`,
    /// `commandPath`). None: a registry agent with default settings.
    pub registry: Option<RegistrySettings>,
    /// The version the registry index lists for the agent (v1 `inspection.version`).
    pub registry_version: Option<String>,
    /// Models whose options the probe reads by selecting each one in its session (v1
    /// `AcpRegistryModelDiscovery.onProbed` answer), in priority order.
    pub discover_models: Vec<String>,
    /// When true and `discover_models` is empty, automatically probe every non-default model that
    /// lacks per-model `_meta` reasoning metadata inside the open probe session (bounded).
    pub discover_all_model_options: bool,
    /// Per-instance, per-binding state for bounded automatic discovery passes.
    pub model_discovery: Option<Arc<registry::ModelDiscovery>>,
    /// Optional outer deadline (for example the host's probe timeout, captured before waiting on
    /// any per-instance probe lock) that bounds automatic model discovery so restoration and
    /// session cleanup finish inside the caller's budget.
    pub discovery_deadline: Option<tokio::time::Instant>,
    /// Antigravity credential settings (v1 `AntigravityAuthConfig`, without the key itself).
    pub antigravity: antigravity::AntigravityProbeSettings,
    /// Names of launch variables the instance marks sensitive (v1 environment variables'
    /// `sensitive`, `secret` or `valueRedacted`): the MiniMax quota gate refuses them as a
    /// profile (minimaxCodeUsageEnrichment.ts:7-35, round 7 part 8a.2). The host sets it from the
    /// instance settings.
    pub sensitive_env: Vec<String>,
    /// The provider instance probed (set per instance by [probe_instance]); None: the driver's
    /// default instance, whose id is the driver kind.
    pub instance_id: Option<String>,
    /// v1 Antigravity `managedDirectory` under GOAT 2's own data dir: an active managed release
    /// there wins over PATH (AntigravityInstallation.ts:290-299).
    pub antigravity_managed: Option<PathBuf>,
}

impl Default for ProbeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            cwd: None,
            launch: None,
            custom_models: Vec::new(),
            registry: None,
            registry_version: None,
            discover_models: Vec::new(),
            discover_all_model_options: false,
            model_discovery: None,
            discovery_deadline: None,
            antigravity: antigravity::AntigravityProbeSettings::default(),
            sensitive_env: Vec::new(),
            instance_id: None,
            antigravity_managed: None,
        }
    }
}

/// A probe that could not open a session.
#[derive(Debug, Clone, PartialEq)]
pub struct AcpProbeFailure {
    pub message: String,
    /// The agent answered session setup with "authentication required".
    pub auth_required: bool,
    /// What `initialize` advertised, for the sign-in actions (v1 normalizeAcpRegistryAuthMethods).
    pub auth_methods: Vec<crate::wire::AuthMethodInfo>,
    /// A sign-in URL the agent printed or sent before failing.
    pub auth_url: Option<String>,
    /// The session did not open within the probe deadline (v1 probe.ts:559-570).
    pub timed_out: bool,
    /// The raw `initialize` result when the agent got that far (env-var and terminal sign-in
    /// details that [crate::wire::AuthMethodInfo] does not keep).
    pub initialize_raw: Option<Value>,
}

/// An open probe session; [AcpProbeSession::close] deletes it when the agent supports that.
pub struct AcpProbeSession {
    pub session: crate::engine::AcpSession,
    pub events: tokio::sync::mpsc::UnboundedReceiver<goat2_engine_api::EngineEvent>,
}

impl AcpProbeSession {
    /// v1 probe.ts:493-498: delete the probe's session (agents that persist sessions would keep one
    /// per probe), then stop the agent within bounded teardown timeouts.
    pub async fn close(self) {
        use goat2_engine_api::EngineSession;
        let _ = tokio::time::timeout(
            PROBE_SESSION_DELETE_TIMEOUT + std::time::Duration::from_secs(2),
            self.session.delete_session(PROBE_SESSION_DELETE_TIMEOUT),
        )
        .await;
        let _ =
            tokio::time::timeout(std::time::Duration::from_secs(5), self.session.shutdown()).await;
    }
}

/// v1 probe.ts:566: the timeout message.
pub fn probe_timeout_message(timeout: std::time::Duration) -> String {
    format!(
        "The ACP agent did not create a test session within {} seconds. Agent startup may be slow; this check retries on the next provider refresh.",
        timeout.as_secs_f64()
    )
}

impl crate::engine::AcpEngineFactory {
    /// Open a session the way v1's provider probe does (probe.ts:410-546): never sign in, wait for
    /// the advertised models and commands, and fail within [PROBE_TIMEOUT]. Use a factory built with
    /// [crate::engine::AcpEngineFactory::for_probe].
    pub async fn open_probe(
        &self,
        spec: goat2_engine_api::SessionSpec,
    ) -> Result<AcpProbeSession, AcpProbeFailure> {
        self.open_probe_within(spec, PROBE_TIMEOUT).await
    }

    /// [Self::open_probe] with v1's `resolveProviderProbeTimeoutMs` deadline. The session start
    /// and the advertisement waits share it (v1 probe.ts:535-569 runs both under one
    /// `timeoutOrElse`; final review finding 20).
    pub async fn open_probe_within(
        &self,
        spec: goat2_engine_api::SessionSpec,
        timeout: std::time::Duration,
    ) -> Result<AcpProbeSession, AcpProbeFailure> {
        self.open_probe_reporting_program(spec, timeout, &mut None)
            .await
    }

    // An initialized agent can still require sign-in. Preserve its actual command
    // on that path too, without changing the public probe failure contract.
    async fn open_probe_reporting_program(
        &self,
        spec: goat2_engine_api::SessionSpec,
        timeout: std::time::Duration,
        program: &mut Option<PathBuf>,
    ) -> Result<AcpProbeSession, AcpProbeFailure> {
        let deadline = tokio::time::Instant::now() + timeout;
        let timed_out = || AcpProbeFailure {
            message: probe_timeout_message(timeout),
            auth_required: false,
            auth_methods: Vec::new(),
            auth_url: None,
            timed_out: true,
            initialize_raw: None,
        };
        let started = match tokio::time::timeout_at(deadline, self.start_inner(spec)).await {
            Err(_) => return Err(timed_out()),
            Ok(Ok(started)) => started,
            Ok(Err(failure)) => {
                *program = failure.program;
                let mut auth_url = None;
                if let Some(mut events) = failure.events {
                    while let Ok(event) = events.try_recv() {
                        if let goat2_engine_api::EngineEvent::AuthRequired {
                            url: Some(url), ..
                        } = event
                        {
                            auth_url = Some(url);
                        }
                    }
                }
                let message = failure.error.to_string();
                return Err(AcpProbeFailure {
                    auth_required: message.contains(crate::engine::AUTH_REQUIRED_PREFIX),
                    message,
                    initialize_raw: failure.init.as_ref().map(|i| i.raw.clone()),
                    auth_methods: failure.init.map(|i| i.auth_methods).unwrap_or_default(),
                    auth_url,
                    timed_out: false,
                });
            }
        };
        *program = Some(started.session.launch_program().to_owned());
        let probe = AcpProbeSession {
            session: started.session,
            events: started.events,
        };
        let (models_grace, commands_grace) = self.advertisement_graces;
        let advertised = tokio::time::timeout_at(
            deadline,
            probe
                .session
                .wait_for_advertisements(models_grace, commands_grace),
        )
        .await;
        if advertised.is_err() {
            // v1's scope finalizer deletes the probe session and stops the agent (probe.ts:521-525).
            probe.close().await;
            return Err(timed_out());
        }
        Ok(probe)
    }

    /// The instance settings [crate::engine::AcpEngineFactory]'s `EngineFactory::probe` reads.
    pub fn with_probe_config(mut self, config: ProbeConfig) -> Self {
        self.probe_config = std::sync::Arc::new(config);
        self
    }

    pub fn probe_config(&self) -> &ProbeConfig {
        &self.probe_config
    }
}

/// `EngineFactory::probe` for ACP flavors: one v1 status check per driver kind.
pub async fn probe_provider(factory: &crate::engine::AcpEngineFactory) -> ProviderProbeResult {
    let config = factory.probe_config().clone();
    match factory.flavor().driver() {
        "grok" => grok::check_grok_provider_status(factory, &config).await,
        "fx" => fx::check_fx_provider_status(factory, &config).await,
        "aside" => aside::check_aside_provider_status(factory, &config).await,
        "antigravity" => {
            let mut config = config;
            match antigravity::prepare_probe(factory, &mut config).await {
                None => antigravity::check_antigravity_provider(factory, &config),
                Some(probe) => probe,
            }
        }
        _ => {
            registry::check_registry_provider_status(factory, &config, None)
                .await
                .provider
        }
    }
}

/// The program that [probe_instance_full] starts first.
pub(crate) fn checked_program(
    factory: &crate::engine::AcpEngineFactory,
    target: &goat2_engine_api::ProviderTarget,
) -> Option<PathBuf> {
    let factory = instance_factory(factory, target).ok()?;
    let config = factory.probe_config();
    if factory.flavor().driver() == "antigravity" {
        return antigravity::first_program(config);
    }
    let cwd = config.cwd.clone().or_else(support::safe_process_cwd);
    let command = effective_command(&factory, config, &cwd.unwrap_or_else(|| ".".into())).ok()?;
    let (_, env) = support::command_environments(&command);
    support::cli_candidates(&command.program, &env).next()
}

/// `EngineFactory::probe_instance`: [probe_provider] for one provider instance. `target.launch`
/// applies over [ProbeConfig::launch] the way `SessionSpec.launch` applies to a session's
/// command (binary replaces, non-empty args replace, env adds); `target.home` selects the
/// flavor's per-account state ([crate::flavor::AcpFlavor::with_home]). Neither path is returned.
pub async fn probe_instance(
    factory: &crate::engine::AcpEngineFactory,
    target: &goat2_engine_api::ProviderTarget,
) -> Result<ProviderProbeResult, goat2_engine_api::EngineError> {
    let factory = instance_factory(factory, target)?;
    Ok(probe_provider(&factory).await)
}

/// `EngineFactory::probe_instance_with`: [probe_instance] with the probe's options. Only
/// Antigravity keeps a model catalog between probes, so only its check reads them
/// ([antigravity::check_antigravity_provider_with]); Grok and fx list their models from the CLI
/// and registry agents from a probe session on every probe.
pub async fn probe_instance_with(
    factory: &crate::engine::AcpEngineFactory,
    target: &goat2_engine_api::ProviderTarget,
    options: &goat2_engine_api::ProbeOptions,
) -> Result<ProviderProbeResult, goat2_engine_api::EngineError> {
    let factory = instance_factory(factory, target)?;
    if factory.flavor().driver() == "antigravity" {
        let mut config = factory.probe_config().clone();
        let skip_spawn = options.skip_heavy_spawn && !options.refresh_models;
        if !skip_spawn && let Some(probe) = antigravity::prepare_probe(&factory, &mut config).await
        {
            return Ok(probe);
        }
        let options = options.clone();
        return tokio::task::spawn_blocking(move || {
            antigravity::check_antigravity_provider_with(&factory, &config, &options)
        })
        .await
        .map_err(|join_err| {
            goat2_engine_api::EngineError::Unavailable(format!(
                "Antigravity provider check task failed: {join_err}"
            ))
        });
    }
    Ok(probe_provider(&factory).await)
}

/// Safe envelope for `probe_instance_full` (leaves >= 6 s margin under host `PROBE_DEADLINE = 44s`).
pub const PROBE_FULL_ENVELOPE: std::time::Duration = std::time::Duration::from_secs(38);
/// Minimum remaining budget to attempt an optional usage fetch.
const MIN_USAGE_BUDGET: std::time::Duration = std::time::Duration::from_secs(1);
/// Maximum optional usage budget per provider.
/// `agy -p /usage` can take 14-20 s under macOS load; its `--print-timeout` is 25 s, plus up to 5 s
/// for a cold `--version` check.
pub const ANTIGRAVITY_MAX_USAGE_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
const GROK_MAX_USAGE_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);

/// `EngineFactory::probe_instance_full`: [probe_instance_with] plus provider-specific usage
/// probes for Antigravity, Grok, and Aside within a bounded envelope well under host
/// `PROBE_DEADLINE`. Registry agents (including MiniMax via `RegistryUsageSink`) and fx return
/// `ProbeUsageUpdate::Unchanged`.
pub async fn probe_instance_full(
    factory: &crate::engine::AcpEngineFactory,
    target: &goat2_engine_api::ProviderTarget,
    options: &goat2_engine_api::ProbeOptions,
) -> Result<goat2_engine_api::ProbeOutcome, goat2_engine_api::EngineError> {
    let started = std::time::Instant::now();
    let factory = instance_factory(factory, target)?;
    let config = factory.probe_config().clone();
    match factory.flavor().driver() {
        "antigravity" => {
            let mut config = config;
            let skip_spawn = options.skip_heavy_spawn && !options.refresh_models;
            if !skip_spawn
                && let Some(probe) = antigravity::prepare_probe(&factory, &mut config).await
            {
                return Ok(goat2_engine_api::ProbeOutcome {
                    probe,
                    usage: goat2_engine_api::ProbeUsageUpdate::Unchanged,
                });
            }
            let remaining = antigravity::LOGIN_STATUS_TIMEOUT.saturating_sub(started.elapsed());
            let identity_changed = !skip_spawn
                && !remaining.is_zero()
                && antigravity::probe_antigravity_login_status(&factory, &config, remaining).await;
            let probe = {
                let factory_for_probe = factory.clone();
                let config_for_probe = config.clone();
                let mut options_for_probe = options.clone();
                if identity_changed
                    && !matches!(
                        factory.flavor().observed_account(),
                        Some(crate::flavor::ObservedAccount::SignedOut)
                    )
                {
                    options_for_probe.refresh_models = true;
                }
                match tokio::task::spawn_blocking(move || {
                    antigravity::check_antigravity_provider_with(
                        &factory_for_probe,
                        &config_for_probe,
                        &options_for_probe,
                    )
                })
                .await
                {
                    Ok(probe) => probe,
                    Err(join_err) => {
                        return Err(goat2_engine_api::EngineError::Unavailable(format!(
                            "Antigravity provider check task failed: {join_err}"
                        )));
                    }
                }
            };
            let remaining = PROBE_FULL_ENVELOPE.saturating_sub(started.elapsed());
            let usage = if skip_spawn || remaining < MIN_USAGE_BUDGET {
                goat2_engine_api::ProbeUsageUpdate::Unchanged
            } else {
                crate::usage_antigravity::probe_antigravity_usage(
                    &factory,
                    &config,
                    &target.instance_id,
                    &probe,
                    remaining.min(ANTIGRAVITY_MAX_USAGE_BUDGET),
                )
                .await
            };
            Ok(goat2_engine_api::ProbeOutcome { probe, usage })
        }
        "grok" => {
            let probe = grok::check_grok_provider_status(&factory, &config).await;
            let remaining = PROBE_FULL_ENVELOPE.saturating_sub(started.elapsed());
            let usage = if remaining < MIN_USAGE_BUDGET {
                goat2_engine_api::ProbeUsageUpdate::Unchanged
            } else {
                crate::usage_grok::probe_grok_usage(
                    &factory,
                    &config,
                    &target.instance_id,
                    &probe,
                    remaining.min(GROK_MAX_USAGE_BUDGET),
                )
                .await
            };
            Ok(goat2_engine_api::ProbeOutcome { probe, usage })
        }
        "aside" => Ok(aside::check_aside_provider_status_with_usage(
            &factory,
            &config,
            &target.instance_id,
        )
        .await),
        _ => {
            let probe = probe_provider(&factory).await;
            Ok(goat2_engine_api::ProbeOutcome {
                probe,
                usage: goat2_engine_api::ProbeUsageUpdate::Unchanged,
            })
        }
    }
}

/// [probe_registry_instance] with an optional MiniMax Code quota reader so `RegistryStatus::usage`
/// is populated when MiniMax quota enrichment is enabled.
pub async fn probe_registry_instance_with_quota(
    factory: &crate::engine::AcpEngineFactory,
    target: &goat2_engine_api::ProviderTarget,
    quota_reader: Option<&minimax::MiniMaxCodeQuotaReader>,
) -> Result<registry::RegistryStatus, goat2_engine_api::EngineError> {
    let factory = instance_factory(factory, target)?;
    let config = factory.probe_config().clone();
    Ok(registry::check_registry_provider_status(&factory, &config, quota_reader).await)
}

pub(crate) fn instance_factory(
    factory: &crate::engine::AcpEngineFactory,
    target: &goat2_engine_api::ProviderTarget,
) -> Result<crate::engine::AcpEngineFactory, goat2_engine_api::EngineError> {
    let factory = factory.for_target(Some(target))?.into_owned();
    let mut config = factory.probe_config().clone();
    config.instance_id = Some(target.instance_id.to_string());
    if let Some(over) = &target.launch {
        config.launch = Some(overlay_launch(config.launch.take(), over));
    }
    if config.antigravity == antigravity::AntigravityProbeSettings::default()
        && let Some(auth) = factory.flavor().antigravity_auth_config()
    {
        config.antigravity = antigravity::AntigravityProbeSettings {
            api_key_set: !auth.api_key.is_empty(),
            gcp_project: auth.gcp_project,
            gcp_location: auth.gcp_location,
        };
    }
    Ok(factory.with_probe_config(config))
}

/// `over` applied on `base` with the session merge rules of the driver's `launch_for`.
pub(crate) fn overlay_launch(base: Option<LaunchSpec>, over: &LaunchSpec) -> LaunchSpec {
    let mut launch = base.unwrap_or_default();
    if let Some(binary) = &over.binary {
        launch.binary = Some(binary.clone());
    }
    if !over.args.is_empty() {
        launch.args = over.args.clone();
    }
    launch
        .env
        .extend(over.env.iter().map(|(k, v)| (k.clone(), v.clone())));
    launch
}

/// RFC 3339 UTC with milliseconds (v1 `DateTime.formatIso`).
pub(crate) fn checked_at_now() -> String {
    crate::items::rfc3339_ms(crate::items::now_ms())
}

/// A `SessionSpec` for probe work: no GOAT MCP server, the default model, the instance launch.
pub(crate) fn probe_spec(
    cwd: &std::path::Path,
    launch: Option<LaunchSpec>,
) -> goat2_engine_api::SessionSpec {
    use goat2_contracts::{EngineConfig, ModelSelection, ProviderInstanceId, RuntimeMode};
    goat2_engine_api::SessionSpec {
        provider_catalog_epoch: 0,
        thread_id: "provider-probe".into(),
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("probe"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("probe"),
                model: "default".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd: cwd.to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: goat2_engine_api::McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
        host_generation: 0,
        process_generation: 0,
        instructions: None,
        instance: launch.map(|launch| goat2_engine_api::ProviderTarget {
            instance_id: ProviderInstanceId::new("probe"),
            launch: Some(launch),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }),
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        prompt_suggestions: false,
        vault_fence: None,
        skills: Default::default(),
    }
}

/// The skills the instance offers in every folder: what its flavor lists for the home folder, without the
/// ones of a project kept there. None when it cannot tell, so the host keeps the list it has.
pub(crate) async fn machine_skills(
    factory: &crate::engine::AcpEngineFactory,
    config: &ProbeConfig,
    program: &std::path::Path,
) -> Option<Vec<goat2_contracts::ServerProviderSkill>> {
    let flavor = Arc::clone(factory.flavor());
    let mut launch = config.launch.clone().unwrap_or_default();
    launch.binary = Some(program.to_owned());
    let home = PathBuf::from(crate::agents::skill_access::launch_home(&launch.env)?);
    let instance = config.instance_id.as_deref().unwrap_or(flavor.driver());
    let target = goat2_engine_api::ProviderTarget {
        instance_id: goat2_contracts::ProviderInstanceId::new(instance),
        launch: Some(launch),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let listed = tokio::task::spawn_blocking(move || flavor.workspace_skills(&target, &home));
    let mut skills = listed.await.ok()??;
    skills.retain(|skill| skill.scope.as_deref() != Some("project"));
    Some(skills)
}

/// The flavor's command with the instance launch applied, as the driver's `launch_for` does.
pub(crate) fn effective_command(
    factory: &crate::engine::AcpEngineFactory,
    config: &ProbeConfig,
    cwd: &std::path::Path,
) -> Result<crate::flavor::LaunchCommand, goat2_engine_api::EngineError> {
    let mut command = factory
        .flavor()
        .launch(&probe_spec(cwd, config.launch.clone()))?;
    if let Some(over) = &config.launch {
        if let Some(binary) = &over.binary {
            command.program = binary.clone();
        }
        if !over.args.is_empty() {
            command.args = over.args.clone();
        }
        for (name, value) in &over.env {
            command
                .env
                .retain(|(n, _)| !goat2_engine_api::process::env_name_matches(n, name));
            command.env.push((name.clone(), value.clone()));
        }
    }
    factory.flavor().finish_launch(&mut command);
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fingerprint_tracks_environment_and_spawn_without_returning_them() {
        let mut env = BTreeMap::from([("PATH".into(), "/fake/bin".into())]);
        let spawn = json!({"command":"fake", "args":["acp"]});
        let first = probe_fingerprint(&env, &spawn);
        assert_eq!(first.len(), 64);
        assert_eq!(first, probe_fingerprint(&env, &spawn));
        env.insert("PATH".into(), "/other/bin".into());
        assert_ne!(first, probe_fingerprint(&env, &spawn));
        env.insert("PATH".into(), "/fake/bin".into());
        assert_ne!(first, probe_fingerprint(&env, &json!({"command":"other"})));
    }

    #[test]
    fn timeout_message_matches_v1() {
        assert_eq!(
            probe_timeout_message(PROBE_TIMEOUT),
            "The ACP agent did not create a test session within 60 seconds. Agent startup may be slow; this check retries on the next provider refresh."
        );
        assert!(
            probe_timeout_message(std::time::Duration::from_millis(90_500))
                .contains("90.5 seconds")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_instance_full_emits_aside_usage_snapshot_and_clears_when_unauthenticated() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::Arc;

        use goat2_contracts::{ProviderInstanceId, ServerProviderState};
        use goat2_engine_api::{ProbeOptions, ProbeUsageUpdate, ProviderTarget};

        let dir = tempfile::tempdir().unwrap();
        let fake_aside_cli = dir.path().join("aside");
        std::fs::write(&fake_aside_cli, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&fake_aside_cli, std::fs::Permissions::from_mode(0o755)).unwrap();

        let bridge = dir.path().join("aside-acp");
        let meta = json!({
            "providerSources": [
                {"id": "aside", "label": "Aside Pro", "available": true}
            ],
            "transport": "remote_control",
            "catalogVerified": true,
            "usage": {
                "planSlug": "pro",
                "planName": "Pro",
                "remainingPercent": 63,
                "usedPercent": 37,
                "resetsAt": "2026-12-30T00:00:00Z",
                "addOnCredits": 12.5,
                "isTrial": true
            }
        });
        let session = json!({
            "sessionId": "acp_probe_aside_usage",
            "configOptions": [{
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": "aside/normal",
                "options": [{"value": "aside/normal", "name": "Normal"}],
                "_meta": meta
            }]
        });
        std::fs::write(dir.path().join("session.json"), session.to_string()).unwrap();
        let script = format!(
            r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | awk -F'"id":' '{{split($2,a,/[,}}]/); print a[1]}}')
  [ -n "$id" ] || continue
  case "$line" in
    *'"initialize"'*) result='{{"protocolVersion":1,"agentInfo":{{"name":"aside-acp","version":"0.2.0"}},"agentCapabilities":{{}},"authMethods":[]}}' ;;
    *'"session/new"'*) result=$(cat "{}/session.json") ;;
    *) result='{{}}' ;;
  esac
  printf '{{"jsonrpc":"2.0","id":%s,"result":%s}}\n' "$id" "$result"
done
"#,
            dir.path().display()
        );
        std::fs::write(&bridge, script).unwrap();
        std::fs::set_permissions(&bridge, std::fs::Permissions::from_mode(0o755)).unwrap();

        let factory = crate::engine::AcpEngineFactory::new(Arc::new(crate::agents::aside::Aside {
            binary_path: Some(bridge),
            ..crate::agents::aside::Aside::default()
        }))
        .with_advertisement_graces(std::time::Duration::ZERO, std::time::Duration::ZERO);

        let target = ProviderTarget {
            instance_id: ProviderInstanceId::new("aside"),
            launch: Some(LaunchSpec {
                binary: None,
                args: Vec::new(),
                env: BTreeMap::from([
                    (
                        "PATH".into(),
                        format!("{}:/usr/bin:/bin", dir.path().display()),
                    ),
                    ("ASIDE_API_TOKEN".into(), "aside_test_token_1234".into()),
                ]),
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let outcome = probe_instance_full(&factory, &target, &ProbeOptions::default())
            .await
            .unwrap();
        assert_eq!(outcome.probe.status, ServerProviderState::Ready);
        let ProbeUsageUpdate::Snapshot(snap) = outcome.usage else {
            panic!("expected Usage Dashboard Snapshot, got {:?}", outcome.usage);
        };
        assert_eq!(snap.provider_instance_id, ProviderInstanceId::new("aside"));
        assert_eq!(snap.status, None);
        assert!(snap.windows.is_empty());
        let credits = snap.credits.as_deref().expect("add-on credits snapshot");
        assert!(credits.has_credits);
        assert!(!credits.unlimited);
        assert_eq!(credits.balance.as_deref(), Some("12.5"));

        // Rejected token (fell back to cli_fallback) must clear stale usage in probe_instance_full.
        let rejected_session = json!({
            "sessionId": "acp_probe_aside_rejected",
            "configOptions": [{
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": "aside/normal",
                "options": [{"value": "aside/normal", "name": "Normal"}],
                "_meta": {
                    "providerSources": [
                        {"id": "aside", "label": "Aside Pro", "available": true}
                    ],
                    "transport": "cli_fallback",
                    "catalogVerified": true,
                    "remoteError": "401 Unauthorized"
                }
            }]
        });
        std::fs::write(
            dir.path().join("session.json"),
            rejected_session.to_string(),
        )
        .unwrap();
        let rejected = probe_instance_full(&factory, &target, &ProbeOptions::default())
            .await
            .unwrap();
        assert_eq!(rejected.probe.status, ServerProviderState::Warning);
        assert_eq!(rejected.usage, ProbeUsageUpdate::Clear);
    }
}

#[cfg(all(test, unix))]
#[path = "probe_cli_path_tests.rs"]
mod cli_path;
