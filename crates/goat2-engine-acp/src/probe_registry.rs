//! Status of ACP registry and local ACP agents, lifted from GOAT v1 (goat-si/goat 916b5ccc1b2),
//! `packages/provider-acp-registry/src/server/`:
//! - `probe.ts:144-202,301-368,389-606` (auth methods, commands, the probe session and its result)
//! - `probeHelpers.ts` (`acpRegistryProbeFailure`, `normalizeAcpRegistryWebUrl`)
//! - `driverSnapshots.ts:36-277` (`buildInitialAcpRegistrySnapshot`, `buildCheckedAcpRegistrySnapshot`,
//!   `checkAcpRegistryProviderStatus`)
//! - `snapshotReadiness.ts` (`acpRegistrySnapshotReadiness`)
//! - `deepSeekProbeHistory.ts` (`isolateDeepSeekProbeHistory`)
//! - `modelDiscovery.ts` (`discoverAcpRegistryModelOptions`)
//! - `agentVersion.ts` (`boundedAgentVersion`), `shellDisplayToken.ts`

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::{
    ProviderOptionDescriptor, ProviderProbeResult, ServerProviderAuthStatus, ServerProviderState,
};
use goat2_engine_api::LaunchSpec;
use serde_json::{Value, json};

use super::minimax::{MiniMaxCodeQuotaReader, QuotaReading};
use super::models::{
    LiveConfiguration, MAX_ID_LENGTH, MAX_NAME_LENGTH, ProbeModes, models_from_discovery,
    normalize_live_configuration, parse_probe_modes, with_learned_model_options,
};
use super::support::{
    CommandResult, auth_status, bounded_opaque_value, bounded_text, command_environments,
    is_missing_probe_tool_result, regex_is, resolve_executable, resolve_provider_probe_timeout,
    safe_process_cwd,
};
use super::{AcpProbeFailure, ProbeConfig, checked_at_now, effective_command, probe_spec};
use crate::engine::{AcpEngineFactory, AcpSession};
use crate::registry::index::{RegistrySettings, Source};

#[path = "probe_discovery.rs"]
mod discovery;
pub use discovery::{ModelDiscovery, discover_model_options};

/// v1 probe.ts:66,70-72; probeHelpers.ts:10.
const MAX_AUTH_METHODS: usize = 32;
const MAX_COMMANDS: usize = 1_024;
const MAX_COMMAND_LINE_LENGTH: usize = 2_048;
const PROBE_TIMEOUT_MS: u64 = 60_000;
const MAX_DESCRIPTION_LENGTH: usize = 1_024;
// Leave time in the host's 30-second envelope for restoration and session deletion.
const AUTO_MODEL_DISCOVERY_HOST_ENVELOPE: Duration = Duration::from_secs(30);

/// v1 `AcpRegistryInspection` as GOAT 2 can tell it: the command the flavor resolved, found or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inspection {
    Ready {
        version: Option<String>,
    },
    Unconfigured,
    NotFound {
        agent_id: String,
    },
    Unsupported {
        agent_id: String,
        version: Option<String>,
    },
    MissingRunner {
        local: bool,
        runner: String,
        version: Option<String>,
    },
    Unprepared {
        agent_id: String,
        version: Option<String>,
    },
    Failed {
        message: String,
    },
}

/// v1 snapshotReadiness.ts: the readiness fields a snapshot shows for an inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Readiness {
    pub installed: bool,
    pub version: Option<String>,
    pub status: ServerProviderState,
    pub message: Option<String>,
}

/// v1 `acpRegistrySnapshotReadiness` (snapshotReadiness.ts:5-60).
pub fn snapshot_readiness(inspection: &Inspection) -> Readiness {
    let r = |installed, version, status, message: Option<String>| Readiness {
        installed,
        version,
        status,
        message,
    };
    match inspection {
        Inspection::Ready { version } => r(true, version.clone(), ServerProviderState::Ready, None),
        Inspection::Unconfigured => r(
            false,
            None,
            ServerProviderState::Warning,
            Some("Select an ACP Registry agent or configure a local ACP executable before starting a thread.".into()),
        ),
        Inspection::NotFound { agent_id } => r(
            false,
            None,
            ServerProviderState::Error,
            Some(format!("ACP Registry does not contain agent '{agent_id}'.")),
        ),
        Inspection::Unsupported { agent_id, version } => r(
            false,
            version.clone(),
            ServerProviderState::Error,
            Some(format!(
                "ACP Registry agent '{agent_id}' has no compatible distribution for this environment."
            )),
        ),
        Inspection::MissingRunner {
            local,
            runner,
            version,
        } => r(
            false,
            version.clone(),
            ServerProviderState::Error,
            Some(if *local {
                "Local ACP executable is not available on this environment's PATH.".into()
            } else {
                format!("ACP executable '{runner}' is not available on this environment's PATH.")
            }),
        ),
        Inspection::Unprepared { agent_id, version } => r(
            false,
            version.clone(),
            ServerProviderState::Warning,
            Some(format!(
                "ACP Registry agent '{agent_id}' has not been prepared on this environment."
            )),
        ),
        Inspection::Failed { message } => r(
            false,
            None,
            ServerProviderState::Error,
            Some(message.clone()),
        ),
    }
}

#[path = "probe_registry_auth.rs"]
mod auth;
pub use auth::*;

/// v1 `ServerProviderSlashCommand`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommand {
    pub name: String,
    pub description: Option<String>,
    pub input_hint: Option<String>,
}

/// v1 `ServerProviderSkill` for a `$name` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSkill {
    pub name: String,
    pub description: Option<String>,
    pub path: String,
}

/// v1 `AcpRegistryAvailableCommands`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AvailableCommands {
    pub slash_commands: Vec<SlashCommand>,
    pub skills: Vec<AgentSkill>,
}

impl AvailableCommands {
    /// Convert normalized ACP advertisements into the provider wire inventories.
    pub fn to_wire(
        &self,
    ) -> (
        Vec<goat2_contracts::ServerProviderSlashCommand>,
        Vec<goat2_contracts::ServerProviderSkill>,
    ) {
        let commands = self
            .slash_commands
            .iter()
            .map(|command| goat2_contracts::ServerProviderSlashCommand {
                name: command.name.clone(),
                description: command.description.clone(),
                input: command
                    .input_hint
                    .clone()
                    .map(|hint| goat2_contracts::ServerProviderSlashCommandInput { hint }),
            })
            .collect();
        let skills = self
            .skills
            .iter()
            .map(|skill| goat2_contracts::ServerProviderSkill {
                name: skill.name.clone(),
                description: skill.description.clone(),
                path: skill.path.clone(),
                scope: None,
                enabled: true,
                display_name: None,
                short_description: None,
                user_invocation_only: None,
                user_invocable: None,
                ..Default::default()
            })
            .collect();
        (commands, skills)
    }
}

/// JS `encodeURIComponent`.
fn encode_uri_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The description of a command its agent tags as a skill: `<what it does> (project skill)`, or
/// `user` / `builtin`. Without the tag; None when the command is not tagged.
fn tagged_skill_description(description: &str) -> Option<&str> {
    let description = description.trim();
    let rest = ["(project skill)", "(user skill)", "(builtin skill)"]
        .iter()
        .find_map(|tag| description.strip_suffix(tag))?;
    (rest.is_empty() || rest.ends_with(char::is_whitespace)).then(|| rest.trim_end())
}

/// Whether `commands` lists a skill `name` that the agent runs as the command `/name`, and none it
/// spells `$name` itself. A picked skill is written `$name` in a message.
pub(crate) fn is_tagged_skill(commands: &[Value], name: &str) -> bool {
    let named = |wanted: &str| {
        commands
            .iter()
            .filter(|command| command.get("name").and_then(Value::as_str) == Some(wanted))
            .collect::<Vec<_>>()
    };
    named(&format!("${name}")).is_empty()
        && named(name).iter().any(|command| {
            command
                .get("description")
                .and_then(Value::as_str)
                .is_some_and(|description| tagged_skill_description(description).is_some())
        })
}

/// v1 `normalizeAcpRegistryCommands` (probe.ts:301-335), plus the commands an agent tags as skills
/// in their description. A skill listed both ways is listed once.
pub fn normalize_registry_commands(commands: &[Value]) -> AvailableCommands {
    let mut seen = HashSet::new();
    let mut skills = HashSet::new();
    let mut out = AvailableCommands::default();
    for command in commands {
        if seen.len() >= MAX_COMMANDS {
            break;
        }
        let Some(name) = command
            .get("name")
            .and_then(Value::as_str)
            .and_then(|n| bounded_opaque_value(n, MAX_ID_LENGTH))
        else {
            continue;
        };
        if !seen.insert(name.to_lowercase()) {
            continue;
        }
        let description = command
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let tagged = tagged_skill_description(description);
        let description = bounded_text(tagged.unwrap_or(description), MAX_DESCRIPTION_LENGTH);
        let description = (!description.is_empty()).then_some(description);
        let hint = command
            .get("input")
            .and_then(|input| input.get("hint"))
            .and_then(Value::as_str)
            .map(|h| bounded_text(h, MAX_DESCRIPTION_LENGTH))
            .filter(|h| !h.is_empty());
        if let Some(skill) = name.strip_prefix('$').or(tagged.map(|_| name.as_str())) {
            let Some(skill) = bounded_opaque_value(skill, MAX_ID_LENGTH) else {
                continue;
            };
            if !skills.insert(skill.to_lowercase()) {
                continue;
            }
            out.skills.push(AgentSkill {
                path: format!("acp://skill/{}", encode_uri_component(&skill)),
                name: skill,
                description,
            });
        } else {
            out.slash_commands.push(SlashCommand {
                name,
                description,
                input_hint: hint,
            });
        }
    }
    out
}

/// v1 `boundedAgentVersion` (agentVersion.ts).
pub fn bounded_agent_version(value: Option<&str>) -> Option<String> {
    let value = value?;
    if value
        .chars()
        .any(|c| (c as u32) <= 0x1f || (0x7f..=0x9f).contains(&(c as u32)))
    {
        return None;
    }
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.chars().take(64).collect())
}

/// v1 `AcpRegistryOperationError.reason` values a probe reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeErrorReason {
    RunnerUnavailable,
    AuthenticationFailed,
    ProbeFailed,
}

/// v1 `AcpRegistryOperationError` from a probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryProbeError {
    pub reason: ProbeErrorReason,
    pub message: String,
    pub auth_methods: Vec<ProbeAuthMethod>,
    /// A sign-in URL the agent sent (v1 `authAction`; GOAT 2's contract has no field for it yet).
    pub auth_url: Option<String>,
}

/// v1 `acpRegistryProbeFailure` (probeHelpers.ts:24-52). GOAT 2's failure carries the stderr tail
/// in its message, so the missing-tool check reads it there.
pub fn classify_probe_failure(
    failure: &AcpProbeFailure,
    auth_methods: Vec<ProbeAuthMethod>,
) -> RegistryProbeError {
    if failure.timed_out {
        return RegistryProbeError {
            reason: ProbeErrorReason::ProbeFailed,
            message: failure.message.clone(),
            auth_methods: Vec::new(),
            auth_url: None,
        };
    }
    if !failure.auth_required
        && is_missing_probe_tool_result(&CommandResult {
            stdout: String::new(),
            stderr: failure.message.clone(),
            code: 1,
        })
    {
        return RegistryProbeError {
            reason: ProbeErrorReason::RunnerUnavailable,
            message: "The ACP agent executable is not installed or not available.".into(),
            auth_methods: Vec::new(),
            auth_url: None,
        };
    }
    let authentication_failed = failure.auth_required
        || regex_is(
            r"(?i)\b(?:authenticat(?:e|ed|es|ing|ion)|credentials?|log(?:[\s-]+)?in)\b",
            &failure.message,
        );
    RegistryProbeError {
        reason: if authentication_failed {
            ProbeErrorReason::AuthenticationFailed
        } else {
            ProbeErrorReason::ProbeFailed
        },
        message: if authentication_failed {
            "The ACP agent could not complete authentication.".into()
        } else if failure.initialize_raw.is_none()
            && let Some(cause) = goat2_engine_api::cli::node_startup_cause(&failure.message)
        {
            cause
        } else {
            "The ACP agent could not create a test session.".into()
        },
        auth_methods,
        auth_url: failure.auth_url.clone().and_then(|u| normalize_web_url(&u)),
    }
}

/// v1 `AcpRegistryProbeResult.sessionManagement` (probe.ts:358-365).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionManagement {
    pub can_list: bool,
    pub can_load: bool,
    pub can_resume: bool,
    pub can_logout: bool,
    pub can_delete: bool,
    pub can_configure_providers: bool,
}

/// v1 `AcpRegistryConfigurationProbeResult`: what one probe session reported.
#[derive(Debug, Clone, PartialEq)]
pub struct RegistryProbe {
    pub agent_version: Option<String>,
    pub auth_methods: Vec<ProbeAuthMethod>,
    pub session_management: SessionManagement,
    pub live: LiveConfiguration,
    pub commands: AvailableCommands,
    /// Per-model options read by model discovery (v1 learned model options, `discovered`).
    pub learned_model_options: BTreeMap<String, Vec<ProviderOptionDescriptor>>,
    /// Shown on the entry when the agent reports modes and none runs without asking
    /// ([crate::registry::modes::full_access_note]).
    pub full_access_note: Option<String>,
    /// Whether the probe session advertised a read-only Plan mode.
    pub supports_plan_mode: bool,
}

/// Everything a registry status check found; [ProviderProbeResult] is what the contract carries.
#[derive(Debug, Clone, PartialEq)]
pub struct RegistryStatus {
    pub provider: ProviderProbeResult,
    pub inspection: Inspection,
    pub probe: Option<RegistryProbe>,
    pub error: Option<RegistryProbeError>,
    /// MiniMax Code quota, when a reader was given and v1's conditions hold.
    pub usage: Option<QuotaReading>,
}

/// The temporary history directory of a DeepSeek probe, removed when dropped.
#[derive(Debug)]
pub struct ProbeTempDir(PathBuf);

impl ProbeTempDir {
    fn create(prefix: &str) -> std::io::Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "{prefix}{}-{nanos}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ProbeTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// v1 `isolateDeepSeekProbeHistory` (deepSeekProbeHistory.ts:10-49): DeepSeek's `dsh acp` persists
/// `session/new` before any prompt and does not advertise `session/delete`, so its probe writes
/// history into a temporary directory through a `--patch` file. None: not DeepSeek.
pub fn isolate_deepseek_probe_history(
    command_path: &str,
    program: &str,
    args: &[String],
) -> Result<Option<(Vec<String>, ProbeTempDir)>, String> {
    let source = if command_path.is_empty() {
        program
    } else {
        command_path
    };
    let executable = source.rsplit(['/', '\\']).next().unwrap_or_default();
    if !regex_is(r"(?i)^dsh(?:\.cmd|\.exe)?$", executable) {
        return Ok(None);
    }
    let separator = args.iter().position(|a| a == "--");
    let launcher = &args[..separator.unwrap_or(args.len())];
    let uses_acp_profile = launcher.first().map(String::as_str) == Some("acp")
        || launcher.iter().any(|a| a == "--profile=acp")
        || launcher
            .windows(2)
            .any(|pair| pair[0] == "--profile" && pair[1] == "acp");
    if !uses_acp_profile {
        return Ok(None);
    }
    let failed =
        |_| "Could not prepare temporary history for the DeepSeek Harness probe.".to_owned();
    let directory = ProbeTempDir::create("goat-dsh-acp-probe-").map_err(failed)?;
    let patch_path = directory.path().join("probe.json");
    let patch = json!([
        {"id": "session-persistence-jsonl", "config": {"root": directory.path().join("sessions")}},
        {"id": "session-projection-cache", "disabled": true}
    ]);
    std::fs::write(&patch_path, patch.to_string()).map_err(failed)?;
    let mut next: Vec<String> = launcher.to_vec();
    next.push("--patch".into());
    next.push(patch_path.to_string_lossy().into_owned());
    next.extend(args[launcher.len()..].iter().cloned());
    Ok(Some((next, directory)))
}

/// The session's modes with descriptions from setup and the current mode it holds now.
fn live_modes(setup: &crate::wire::SessionSetup) -> Option<ProbeModes> {
    let mut modes = parse_probe_modes(&setup.raw)?;
    if let Some(current) = &setup.modes {
        modes.current_mode_id = current.current_mode_id.clone();
    }
    Some(modes)
}

fn present(value: Option<&Value>) -> bool {
    value.is_some_and(|v| !v.is_null())
}

/// v1 `acpRegistryProbeResult` (probe.ts:337-368) for an open probe session.
async fn read_probe_session(
    session: &AcpSession,
    spawn: (&str, &[String]),
    config: &ProbeConfig,
    deadline: tokio::time::Instant,
) -> RegistryProbe {
    let init = session.initialize_info();
    let setup = session.session_setup();
    let modes = live_modes(&setup);
    // config_option_update replaces the full option set, so an empty notice is authoritative.
    let mut live = normalize_live_configuration(
        &setup.config_options,
        modes.as_ref(),
        setup.raw.get("models"),
        true,
    );
    live.prompt_audio = init.prompt_audio;
    let caps = init
        .raw
        .get("agentCapabilities")
        .cloned()
        .unwrap_or(Value::Null);
    let session_caps = caps
        .get("sessionCapabilities")
        .cloned()
        .unwrap_or(Value::Null);
    let commands = normalize_registry_commands(&session.available_commands().unwrap_or_default());
    let (mode_choices, current_mode) =
        crate::registry::modes::mode_choices(setup.modes.as_ref(), &setup.config_options);
    let full_access_note =
        crate::registry::modes::full_access_note(&mode_choices, current_mode.as_deref());
    let supports_plan_mode = crate::registry::modes::plan_mode(&mode_choices).is_some();
    // Runs in the probe session before it is deleted, outside the setup deadline.
    let agent_version = bounded_agent_version(init.agent_version.as_deref());
    let learned_model_options = if !config.discover_models.is_empty() {
        discovery::discover_model_options_for_probe(
            session,
            live.current_model_id.as_deref(),
            &config.discover_models,
        )
        .await
    } else if config.discover_all_model_options {
        discovery::automatic(session, &live, agent_version.clone(), config, deadline).await
    } else {
        BTreeMap::new()
    };
    RegistryProbe {
        agent_version,
        auth_methods: normalize_auth_methods(Some(&init.raw), Some(spawn)),
        session_management: SessionManagement {
            can_list: present(session_caps.get("list")),
            can_load: caps.get("loadSession").and_then(Value::as_bool) == Some(true),
            can_resume: present(session_caps.get("resume")),
            can_logout: present(caps.get("auth").and_then(|a| a.get("logout"))),
            can_delete: present(session_caps.get("delete")),
            can_configure_providers: present(caps.get("providers")),
        },
        live,
        commands,
        learned_model_options,
        full_access_note,
        supports_plan_mode,
    }
}

/// v1 `baseSnapshot` (driverSnapshots.ts:36-96), the fields GOAT 2's contract carries.
#[allow(clippy::too_many_arguments)]
fn base_snapshot(
    enabled: bool,
    settings: &RegistrySettings,
    checked_at: String,
    installed: bool,
    version: Option<String>,
    status: ServerProviderState,
    mut auth: goat2_contracts::ServerProviderAuth,
    message: Option<String>,
    probe: Option<&RegistryProbe>,
    binary_path: Option<String>,
) -> ProviderProbeResult {
    auth.can_logout = Some(auth.can_logout.unwrap_or(false));
    let custom = settings.resolved_custom_models();
    let mut models = models_from_discovery(probe.map(|p| &p.live), &custom, &[]);
    if let Some(probe) = probe {
        models = with_learned_model_options(&models, &probe.learned_model_options);
        super::models::apply_generic_acp_audio_capabilities(&mut models, probe.live.prompt_audio);
    }
    let version = version.and_then(|v| {
        let trimmed = v.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    });
    let trim_opt = |value: Option<String>| {
        value.and_then(|s| {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        })
    };
    auth.auth_type = trim_opt(auth.auth_type);
    auth.label = trim_opt(auth.label);
    auth.email = trim_opt(auth.email);
    ProviderProbeResult {
        slash_commands: probe.map(|probe| probe.commands.to_wire().0),
        skills: probe.map(|probe| probe.commands.to_wire().1),
        installed,
        version,
        installed_version: None,
        cli: None,
        binary_path: if installed {
            trim_opt(binary_path)
        } else {
            None
        },
        status: if enabled {
            status
        } else {
            ServerProviderState::Disabled
        },
        auth,
        provider_sources: probe
            .map(|p| p.live.provider_sources.clone())
            .filter(|s| !s.is_empty()),
        models,
        catalog_freshness: None,
        catalog_fetched_at: None,
        checked_at,
        message: trim_opt(message),
    }
}

/// v1 `buildInitialAcpRegistrySnapshot` (driverSnapshots.ts:122-137).
pub fn initial_registry_snapshot(
    enabled: bool,
    settings: &RegistrySettings,
) -> ProviderProbeResult {
    base_snapshot(
        enabled,
        settings,
        checked_at_now(),
        false,
        None,
        ServerProviderState::Warning,
        auth_status(ServerProviderAuthStatus::Unknown),
        Some(if enabled {
            "Checking ACP Registry agent readiness...".into()
        } else {
            "ACP Registry is disabled in GOAT settings.".into()
        }),
        None,
        None,
    )
}

/// v1 `buildCheckedAcpRegistrySnapshot` (driverSnapshots.ts:139-205).
pub fn checked_registry_snapshot(
    enabled: bool,
    settings: &RegistrySettings,
    checked_at: String,
    inspection: &Inspection,
    probe: Option<&RegistryProbe>,
    error: Option<&RegistryProbeError>,
    binary_path: Option<String>,
) -> ProviderProbeResult {
    let readiness = snapshot_readiness(inspection);
    let local = matches!(settings.source, Source::Local);
    let advertised = error
        .filter(|e| e.reason == ProbeErrorReason::AuthenticationFailed)
        .and_then(|e| {
            e.auth_methods
                .iter()
                .find(|m| m.id == settings.auth_method_id)
                .or_else(|| e.auth_methods.first())
        });
    let authentication_message = advertised.map(|method| {
        if method.kind == "terminal" && method.command.is_some() {
            format!(
                "Sign in in provider settings using \"{}\". The login terminal runs on this environment.",
                method.name
            )
        } else if method.kind == "env_var" && !method.env_var_names.is_empty() {
            format!(
                "Set {} under this instance's environment variables in provider settings. GOAT will detect it on the next provider refresh.",
                method.env_var_names.join(", ")
            )
        } else {
            format!("Sign in in provider settings using \"{}\".", method.name)
        }
    });
    let runner_unavailable = error.is_some_and(|e| e.reason == ProbeErrorReason::RunnerUnavailable);
    let auth = if let Some(probe) = probe {
        // Discovery sessions and an empty auth-method list do not prove sign-in.
        let mut auth = auth_status(ServerProviderAuthStatus::Unknown);
        auth.can_logout = Some(probe.session_management.can_logout);
        auth
    } else if error.is_some_and(|e| e.reason == ProbeErrorReason::AuthenticationFailed) {
        let mut auth = auth_status(ServerProviderAuthStatus::Unauthenticated);
        if let Some(method) = advertised {
            auth.auth_type = Some(method.kind.clone());
            auth.label = Some(method.name.clone());
        }
        auth
    } else {
        auth_status(ServerProviderAuthStatus::Unknown)
    };
    base_snapshot(
        enabled,
        settings,
        checked_at,
        if runner_unavailable {
            false
        } else {
            readiness.installed
        },
        if runner_unavailable {
            None
        } else if local {
            probe
                .and_then(|p| p.agent_version.clone())
                .or(readiness.version.clone())
        } else {
            readiness.version.clone()
        },
        // Failed discovery is a warning: an installed agent may still run real turns.
        if error.is_some() {
            ServerProviderState::Warning
        } else {
            readiness.status
        },
        auth,
        match error {
            Some(error) => Some(authentication_message.unwrap_or_else(|| error.message.clone())),
            None => readiness
                .message
                .or_else(|| probe.and_then(|p| p.full_access_note.clone())),
        },
        probe,
        binary_path,
    )
}

/// v1 `checkAcpRegistryProviderStatus` (driverSnapshots.ts:207-277) with v1's
/// `probeAcpRegistryConfiguration` (probe.ts:389-606). A `quota_reader` also reads the MiniMax Code
/// quota under v1's conditions (`minimaxCodeUsageEnrichment.ts`).
pub async fn check_registry_provider_status(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
    quota_reader: Option<&MiniMaxCodeQuotaReader>,
) -> RegistryStatus {
    let settings = config.registry.clone().unwrap_or_default();
    let enabled = config.enabled && settings.enabled;
    let checked_at = checked_at_now();
    if !enabled {
        if let Some(discovery) = &config.model_discovery {
            discovery.clear();
        }
        return RegistryStatus {
            provider: initial_registry_snapshot(false, &settings),
            inspection: Inspection::Unconfigured,
            probe: None,
            error: None,
            usage: None,
        };
    }
    let local = matches!(settings.source, Source::Local);
    let agent_id = match factory.flavor().engine_driver() {
        goat2_contracts::EngineDriver::AcpRegistry { agent_id } => agent_id,
        _ => settings.agent_id.clone(),
    };
    let cwd = config
        .cwd
        .clone()
        .or_else(safe_process_cwd)
        .unwrap_or_else(|| PathBuf::from("."));
    let finish = |inspection: Inspection,
                  probe: Option<RegistryProbe>,
                  error: Option<RegistryProbeError>,
                  binary: Option<String>,
                  usage: Option<QuotaReading>| {
        if probe.is_none()
            && let Some(discovery) = &config.model_discovery
        {
            discovery.clear();
        }
        RegistryStatus {
            provider: checked_registry_snapshot(
                enabled,
                &settings,
                checked_at.clone(),
                &inspection,
                probe.as_ref(),
                error.as_ref(),
                binary,
            ),
            inspection,
            probe,
            error,
            usage,
        }
    };
    let command = match effective_command(factory, config, &cwd) {
        Ok(command) => command,
        Err(error) => {
            return finish(
                Inspection::Failed {
                    message: format!("Could not inspect ACP Registry agent: {error}"),
                },
                None,
                None,
                None,
                None,
            );
        }
    };
    let program = command.program.to_string_lossy().into_owned();
    if (local && program.trim().is_empty()) || (!local && agent_id.trim().is_empty()) {
        return finish(Inspection::Unconfigured, None, None, None, None);
    }
    let (instance_env, child_env) = command_environments(&command);
    let Some(resolved) = resolve_executable(&command.program, Some(&cwd), &child_env) else {
        let runner = Path::new(&program)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or(program.clone());
        return finish(
            Inspection::MissingRunner {
                local,
                runner,
                version: if local {
                    None
                } else {
                    bounded_agent_version(config.registry_version.as_deref())
                },
            },
            None,
            None,
            None,
            None,
        );
    };
    let inspection = Inspection::Ready {
        version: if local {
            None
        } else {
            bounded_agent_version(config.registry_version.as_deref())
        },
    };
    let binary_path = Some(resolved.to_string_lossy().into_owned());

    // MiniMax Code quota (v1 enrichUsageLimits), independent of the probe session.
    let usage = match quota_reader {
        Some(reader)
            if settings.read_mini_max_code_quota
                && settings.is_minimax_code()
                && super::minimax::has_explicit_quota_profile(
                    config
                        .launch
                        .as_ref()
                        .map(|l| {
                            l.env
                                .iter()
                                .map(|(name, value)| super::minimax::InstanceVariable {
                                    name: name.clone(),
                                    value: value.clone(),
                                    sensitive: config.sensitive_env.contains(name),
                                })
                                .collect::<Vec<_>>()
                        })
                        .as_deref(),
                ) =>
        {
            Some(reader.read(&instance_env, &command.args).await)
        }
        _ => None,
    };

    let mut args = command.args.clone();
    let _history = match isolate_deepseek_probe_history(&settings.command_path, &program, &args) {
        Ok(Some((next, directory))) => {
            args = next;
            Some(directory)
        }
        Ok(None) => None,
        Err(message) => {
            return finish(
                inspection,
                None,
                Some(RegistryProbeError {
                    reason: ProbeErrorReason::ProbeFailed,
                    message,
                    auth_methods: Vec::new(),
                    auth_url: None,
                }),
                binary_path,
                usage,
            );
        }
    };
    let mut env = BTreeMap::new();
    for (name, value) in &command.env {
        super::support::set_env(&mut env, name.clone(), value.clone());
    }
    super::support::provider_probe_environment(&mut env);
    let spec = probe_spec(
        &cwd,
        Some(LaunchSpec {
            // Keep PATH searches open until the ACP initialize handshake.
            binary: Some(
                if command.program.file_name() == Some(command.program.as_os_str()) {
                    command.program.clone()
                } else {
                    resolved.clone()
                },
            ),
            args: args.clone(),
            env,
        }),
    );
    let timeout = resolve_provider_probe_timeout("acp_registry", PROBE_TIMEOUT_MS, &instance_env);
    let local_deadline =
        tokio::time::Instant::now() + timeout.min(AUTO_MODEL_DISCOVERY_HOST_ENVELOPE);
    let discovery_deadline = config
        .discovery_deadline
        .map_or(local_deadline, |outer| outer.min(local_deadline));
    let probe_factory = factory.clone().for_probe();
    let mut launched = None;
    let opened = probe_factory
        .open_probe_reporting_program(spec, timeout, &mut launched)
        .await;
    let actual = launched
        .as_deref()
        .filter(|path| path.is_absolute())
        .unwrap_or(&resolved);
    let binary_path = Some(actual.to_string_lossy().into_owned());
    let program = actual.to_string_lossy();
    match opened {
        Ok(session) => {
            let probe = read_probe_session(
                &session.session,
                (&program, &command.args),
                config,
                discovery_deadline,
            )
            .await;
            session.close().await;
            finish(inspection, Some(probe), None, binary_path, usage)
        }
        Err(failure) => {
            let methods = normalize_auth_methods(
                failure.initialize_raw.as_ref(),
                Some((&program, &command.args)),
            );
            let error = classify_probe_failure(&failure, methods);
            finish(inspection, None, Some(error), binary_path, usage)
        }
    }
}

#[cfg(test)]
#[path = "probe_registry_tests.rs"]
mod tests;
