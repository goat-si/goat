//! Grok status, lifted from GOAT v1 (goat-si/goat 916b5ccc1b2)
//! `packages/provider-grok/src/server/status.ts` (`checkGrokProviderStatus` :403-623, models and
//! reasoning options :119-297), `probeEnvironment.ts` (`grokProbeEnvironment`), `auth.ts:20`
//! (`XAI_API_KEY`) and `acpSupport.ts:133-144,248-260` (spawn args, base model id, effort tokens).
//!
//! v1 reads `grok --version` and `grok models`, then an ACP `initialize` only: never `authenticate`
//! or `session/new`, so the check cannot open a browser login or boot workspace MCP servers.
//! GOAT 2 also runs `grok inspect --json` from the home folder for the skills of the machine row.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::{
    ModelCapabilities, ProviderOptionChoice, ProviderOptionDescriptor, ProviderProbeResult,
    ServerProviderAuth, ServerProviderAuthStatus, ServerProviderCli, ServerProviderModel,
    ServerProviderState,
};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use super::support::{
    AUTH_PROBE_TIMEOUT_MS, SpawnFailure, auth_status, built_in_model, classify_spawn_failure,
    cli_candidates, command_environments, create_model_capabilities, empty_capabilities,
    parse_cli_version_result, probe_homes, probe_version, provider_models_from_settings,
    resolve_executable, resolve_provider_probe_timeout, safe_process_cwd, spawn_and_collect,
    spawn_failure_message_with_homes, with_login_shell_path_note,
};
use super::{ProbeConfig, checked_at_now, effective_command};
use crate::engine::AcpEngineFactory;
use crate::registry::settings::CustomModelSetting as CustomModel;

/// v1 status.ts:67-71: Grok writes its initialize result after startup work that measured 9-14 s.
pub const VERSION_PROBE_TIMEOUT_MS: u64 = 10_000;
pub const GROK_ACP_INITIALIZE_TIMEOUT_MS: u64 = 20_000;
/// v1 acpSupport.ts:248.
pub const GROK_DEFAULT_MODEL_SLUG: &str = "grok-build";
/// v1 auth.ts:20.
pub const GROK_API_KEY_ENV: &str = "XAI_API_KEY";
/// v1 status.ts:134.
const GROK_EFFORT_RANK: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

/// v1 `resolveGrokAcpBaseModelId` (acpSupport.ts:250-254); Grok has no model slug aliases.
pub fn resolve_grok_base_model_id(model: Option<&str>) -> String {
    match model.map(str::trim) {
        Some(trimmed) if !trimmed.is_empty() => trimmed.to_owned(),
        _ => GROK_DEFAULT_MODEL_SLUG.to_owned(),
    }
}

/// v1 `isValidGrokReasoningEffortToken` (acpSupport.ts:256-260).
pub fn is_valid_reasoning_effort_token(value: &str) -> bool {
    let mut chars = value.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && value.len() <= 32
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// v1 `GROK_BUILT_IN_MODELS` (status.ts:73-80).
fn built_in_models() -> Vec<ServerProviderModel> {
    let mut model = built_in_model(GROK_DEFAULT_MODEL_SLUG, "Grok Build");
    model.capabilities = Some(empty_capabilities());
    vec![model]
}

/// v1 `grokModelsFromSettings` (status.ts:119-124).
fn grok_models_from_settings(
    custom: &[CustomModel],
    built_in: Vec<ServerProviderModel>,
) -> Vec<ServerProviderModel> {
    provider_models_from_settings(built_in, custom, Some(empty_capabilities()))
}

fn non_empty(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// v1 `grokReasoningOptionsFromModel` (status.ts:136-206): (options, currentValue).
pub fn grok_reasoning_options(meta: Option<&Value>) -> (Vec<ProviderOptionChoice>, Option<String>) {
    let Some(meta) = meta.filter(|m| m.is_object()) else {
        return (Vec::new(), None);
    };
    if meta.get("supportsReasoningEffort") == Some(&Value::Bool(false)) {
        return (Vec::new(), None);
    }
    let current_effort = non_empty(meta.get("reasoningEffort"));
    let mut seen = HashSet::new();
    let mut options: Vec<(ProviderOptionChoice, bool)> = Vec::new();
    for entry in meta
        .get("reasoningEfforts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if !entry.is_object() {
            continue;
        }
        let raw_value = non_empty(entry.get("value"));
        let raw_id = non_empty(entry.get("id"));
        let value = raw_value
            .filter(|v| is_valid_reasoning_effort_token(v))
            .or(raw_id.filter(|v| is_valid_reasoning_effort_token(v)));
        let Some(value) = value else { continue };
        if !seen.insert(value.clone()) {
            continue;
        }
        options.push((
            ProviderOptionChoice {
                label: non_empty(entry.get("label")).unwrap_or_else(|| value.clone()),
                description: non_empty(entry.get("description")),
                id: value,
                is_default: None,
            },
            entry.get("default") == Some(&Value::Bool(true))
                || entry.get("isDefault") == Some(&Value::Bool(true)),
        ));
    }
    let current = current_effort.filter(|c| options.iter().any(|(o, _)| &o.id == c));
    let defaults: Vec<&String> = options
        .iter()
        .filter(|(_, advertised)| *advertised)
        .map(|(o, _)| &o.id)
        .collect();
    let selected_default = defaults
        .iter()
        .find(|id| Some(**id) == current.as_ref())
        .or(defaults.first())
        .map(|id| (*id).clone());
    let rank = |id: &str| GROK_EFFORT_RANK.iter().position(|r| *r == id);
    if options.iter().all(|(o, _)| rank(&o.id).is_some()) {
        options.sort_by_key(|(o, _)| rank(&o.id));
    }
    let options: Vec<ProviderOptionChoice> = options
        .into_iter()
        .map(|(mut o, _)| {
            if Some(&o.id) == selected_default.as_ref() {
                o.is_default = Some(true);
            }
            o
        })
        .collect();
    (options, current.or(selected_default))
}

/// v1 `buildGrokModelCapabilities` (status.ts:208-228).
pub fn grok_model_capabilities(meta: Option<&Value>) -> ModelCapabilities {
    let (options, current) = grok_reasoning_options(meta);
    if options.is_empty() {
        return empty_capabilities();
    }
    create_model_capabilities(vec![ProviderOptionDescriptor::Select {
        id: "reasoningEffort".into(),
        label: "Reasoning".into(),
        description: None,
        options,
        current_value: current,
        prompt_injected_values: None,
        role: None,
    }])
}

/// v1 `buildGrokModelsFromSessionModelState` (status.ts:230-254).
pub fn grok_models_from_model_state(state: Option<&Value>) -> Vec<ServerProviderModel> {
    let Some(state) = state else {
        return Vec::new();
    };
    let current = state
        .get("currentModelId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for model in state
        .get("availableModels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(model_id) = model.get("modelId").and_then(Value::as_str) else {
            continue;
        };
        let slug = resolve_grok_base_model_id(Some(model_id));
        if !seen.insert(slug.clone()) {
            continue;
        }
        let name = model
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or(&slug)
            .to_owned();
        let mut entry = built_in_model(slug, name);
        if model_id.trim() == current {
            entry.is_default = Some(true);
        }
        entry.capabilities = Some(grok_model_capabilities(model.get("_meta")));
        out.push(entry);
    }
    out
}

/// v1 `sessionModelStateFromInitialize` (provider-acp runtimeModel.ts:1234-1240), with v1's
/// `isSessionModelState` shape check.
pub fn session_model_state_from_initialize(initialize: &Value) -> Option<&Value> {
    let state = initialize.get("_meta")?.get("modelState")?;
    let valid = state.get("currentModelId").is_some_and(Value::is_string)
        && state
            .get("availableModels")
            .and_then(Value::as_array)
            .is_some_and(|list| {
                list.iter().all(|m| {
                    m.get("modelId").is_some_and(Value::is_string)
                        && m.get("name").is_some_and(Value::is_string)
                })
            });
    valid.then_some(state)
}

/// v1 `GrokModelsCliOutput`.
#[derive(Debug, Clone, PartialEq)]
pub struct GrokModelsCliOutput {
    pub authenticated: Option<bool>,
    pub models: Vec<ServerProviderModel>,
}

/// v1 `parseGrokModelsCliOutput` (status.ts:261-290): the exit status is always 0; only the text
/// tells the login state.
pub fn parse_grok_models_cli_output(output: &str) -> GrokModelsCliOutput {
    let lower = output.to_lowercase();
    let authenticated = if lower.contains("you are logged in") {
        Some(true)
    } else if lower.contains("not authenticated") || lower.contains("not logged in") {
        Some(false)
    } else {
        None
    };
    let bullet = regex::Regex::new(r"^\s*[*-]\s+(\S+)(.*)$").expect("valid pattern");
    let mut seen = HashSet::new();
    let mut models = Vec::new();
    for line in output.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let Some(found) = bullet.captures(line) else {
            continue;
        };
        let slug = resolve_grok_base_model_id(found.get(1).map(|m| m.as_str()));
        if !seen.insert(slug.clone()) {
            continue;
        }
        let rest = found.get(2).map(|m| m.as_str()).unwrap_or_default();
        let mut model = built_in_model(slug.clone(), display_name_from_slug(&slug));
        if rest.to_lowercase().contains("(default)") {
            model.is_default = Some(true);
        }
        model.capabilities = Some(empty_capabilities());
        models.push(model);
    }
    GrokModelsCliOutput {
        authenticated,
        models,
    }
}

/// v1 `displayNameFromGrokModelSlug` (status.ts:292-297).
fn display_name_from_slug(slug: &str) -> String {
    slug.split(['-', '_'])
        .map(|part| {
            if part.eq_ignore_ascii_case("grok") {
                "Grok"
            } else {
                part
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// v1 `grokAcpSpawnArgs(undefined)` (acpSupport.ts:133-137): the probe runs no permission mode.
pub const GROK_PROBE_ACP_ARGS: [&str; 2] = ["agent", "stdio"];

/// Send `initialize` to an ACP agent over stdio and return its result, nothing more (v1
/// `discoverGrokMetadataViaAcpInitialize`, status.ts:383-401). The child is killed on return.
/// Lines are read with the driver's bounded frame reader, so a line past 16 Mi characters fails
/// the probe before it is held whole (v1 effect-acp strictParser.ts:18-30; final review 6
/// finding D1).
pub async fn acp_initialize_only(
    program: &Path,
    args: &[String],
    env: &BTreeMap<String, String>,
    cwd: Option<&Path>,
    params: Value,
) -> Result<Value, String> {
    // Resolved against the child's PATH so std keeps posix_spawn (crate::process module docs).
    // On Windows an npm shim is followed to what it runs (crate::process::resolve_launch).
    goat2_engine_api::vault_fence::refuse_unasked().map_err(|e| format!("spawn: {e}"))?;
    let (resolved, lead_args) = crate::process::resolve_launch(
        program,
        &|name| crate::probe::support::env_get(env, name).map(std::ffi::OsString::from),
        cwd,
    )
    .map_err(|e| format!("spawn: {e}"))?;
    // No Node inspector in the child, in its argv or its environment (goat2_engine_api::node_inspector).
    let env_set: Vec<(std::ffi::OsString, std::ffi::OsString)> =
        env.iter().map(|(k, v)| (k.into(), v.into())).collect();
    let argv: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
    let (argv, _) = goat2_engine_api::node_inspector::strip_inspector_args(
        if lead_args.is_empty() {
            resolved.as_os_str()
        } else {
            program.as_os_str()
        },
        &argv,
        &env_set,
        false,
        cwd,
    );
    let mut command = tokio::process::Command::new(resolved);
    goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
    command
        .args(lead_args)
        .args(argv)
        .env_clear()
        .envs(env)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    goat2_engine_api::node_inspector::remove_inspector_node_options(command.as_std_mut(), false);
    let (mut child, tree) = goat2_engine_api::spawn_guard::ProcessTree::spawn(
        &mut command,
        crate::process::spawn_retrying_text_busy,
    )
    .map_err(|e| format!("spawn: {e}"))?;
    let mut group = crate::probe::support::GroupGuard::new(child.id());
    #[cfg(all(test, unix))]
    if tests::HOLD_WRITE_UNTIL_EXIT
        .try_with(|hold| *hold)
        .unwrap_or(false)
    {
        tests::wait_for_exit_without_reaping(child.id()).await;
    }
    let init_result = async {
        let mut stdin = child.stdin.take().ok_or_else(|| "no stdin".to_owned())?;
        let stdout = child.stdout.take().ok_or_else(|| "no stdout".to_owned())?;
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params});
        let written = async {
            stdin.write_all(format!("{request}\n").as_bytes()).await?;
            stdin.flush().await
        }
        .await;
        // A child that exits before reading closes its stdin, and the write fails with a broken
        // pipe. Its exit status says more than the write error, so read on: stdout then ends and
        // the exit-status path below reports it.
        if let Err(e) = written
            && e.kind() != std::io::ErrorKind::BrokenPipe
        {
            return Err(format!("write: {e}"));
        }
        let mut reader = tokio::io::BufReader::new(stdout);
        while let Some(line) = crate::engine::read_frame(&mut reader)
            .await
            .map_err(|e| format!("read: {e}"))?
        {
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if message.get("id") != Some(&json!(1)) || message.get("method").is_some() {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(format!("initialize: {error}"));
            }
            let result = message.get("result").cloned().unwrap_or(Value::Null);
            let init = crate::wire::InitializeInfo::from_value(&result);
            if let Some(message) = crate::engine::unsupported_protocol_version(&init) {
                return Err(message);
            }
            return Ok(Some(result));
        }
        Ok(None)
    }
    .await;
    match init_result {
        Ok(Some(result)) => {
            group.kill_now();
            tree.kill(&mut child);
            let _ = tokio::time::timeout(Duration::from_millis(500), child.wait()).await;
            Ok(result)
        }
        Err(error) => {
            group.kill_now();
            tree.kill(&mut child);
            let _ = tokio::time::timeout(Duration::from_millis(500), child.wait()).await;
            Err(error)
        }
        Ok(None) => {
            let exit_detail = match tokio::time::timeout(Duration::from_millis(500), child.wait())
                .await
            {
                Ok(Ok(status)) => {
                    tree.close();
                    group.disarm();
                    Some(status.to_string())
                }
                _ => {
                    group.kill_now();
                    tree.kill(&mut child);
                    let _ = tokio::time::timeout(Duration::from_millis(500), child.wait()).await;
                    None
                }
            };
            match exit_detail {
                Some(status) => Err(format!(
                    "the agent exited before answering initialize ({status})"
                )),
                None => Err("the agent closed stdout before answering initialize".into()),
            }
        }
    }
}

/// v1 `makeGrokAcpRuntime` initialize request: `clientType: extension` (acpSupport.ts:194), with
/// the version v1's runtime offered (AcpSessionRuntime.ts:1427).
fn grok_initialize_params() -> Value {
    json!({
        "protocolVersion": crate::engine::OFFERED_PROTOCOL_VERSION,
        "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
        "clientInfo": {"name": "goat2-provider-probe", "version": "0.0.0"},
        "_meta": {"clientType": "extension"}
    })
}

/// What v1 `buildServerProvider` (snapshotProbe.ts:316-373) takes besides the probe fields.
struct Snapshot {
    checked_at: String,
    enabled: bool,
    binary_path: Option<String>,
    models: Vec<ServerProviderModel>,
    skills: Option<Vec<goat2_contracts::ServerProviderSkill>>,
}

impl Snapshot {
    /// v1 `buildServerProvider` with v1's `ProviderProbeResult` fields as arguments.
    #[allow(clippy::too_many_arguments)]
    fn build(
        &self,
        installed: bool,
        cli: Option<ServerProviderCli>,
        version: Option<String>,
        status: ServerProviderState,
        auth: ServerProviderAuth,
        message: Option<String>,
        models: Option<Vec<ServerProviderModel>>,
        live_catalog: bool,
    ) -> ProviderProbeResult {
        let models = models.unwrap_or_else(|| self.models.clone());
        let catalog_freshness = if models.is_empty() {
            None
        } else if live_catalog {
            Some(goat2_contracts::CatalogFreshness::Live)
        } else {
            Some(goat2_contracts::CatalogFreshness::CuratedFallback)
        };
        ProviderProbeResult {
            slash_commands: None,
            skills: self.skills.clone(),
            installed,
            version,
            installed_version: None,
            cli,
            binary_path: if installed {
                self.binary_path.clone()
            } else {
                None
            },
            status: if self.enabled {
                status
            } else {
                ServerProviderState::Disabled
            },
            auth,
            provider_sources: None,
            models,
            catalog_freshness,
            catalog_fetched_at: live_catalog.then(|| self.checked_at.clone()),
            checked_at: self.checked_at.clone(),
            message,
        }
    }
}

/// Run `grok models` once (v1 `probeGrokModels`, status.ts:317-346): only a clean exit is parsed.
async fn probe_grok_models(
    program: &Path,
    env: &BTreeMap<String, String>,
    timeout: Duration,
) -> GrokModelsCliOutput {
    match spawn_and_collect(program, &["models".to_owned()], env, None, timeout).await {
        Ok(Some(output)) if output.code == 0 => {
            parse_grok_models_cli_output(&format!("{}\n{}", output.stdout, output.stderr))
        }
        _ => GrokModelsCliOutput {
            authenticated: None,
            models: Vec::new(),
        },
    }
}

/// v1 `checkGrokProviderStatus` (status.ts:403-623).
pub async fn check_grok_provider_status(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
) -> ProviderProbeResult {
    let unknown = || auth_status(ServerProviderAuthStatus::Unknown);
    let fallback = grok_models_from_settings(&config.custom_models, built_in_models());
    let mut snapshot = Snapshot {
        checked_at: checked_at_now(),
        enabled: config.enabled,
        binary_path: None,
        models: fallback.clone(),
        skills: None,
    };
    if !config.enabled {
        return snapshot.build(
            false,
            None,
            None,
            ServerProviderState::Warning,
            unknown(),
            Some("Grok is disabled in GOAT settings.".into()),
            None,
            false,
        );
    }
    let Some(spawn_cwd) = safe_process_cwd() else {
        return snapshot.build(
            true,
            None,
            None,
            ServerProviderState::Error,
            unknown(),
            Some("The GOAT server process cannot access its working directory.".into()),
            None,
            false,
        );
    };
    let command = match effective_command(factory, config, &spawn_cwd) {
        Ok(command) => command,
        Err(error) => {
            return snapshot.build(
                true,
                None,
                None,
                ServerProviderState::Error,
                unknown(),
                Some(format!("Failed to execute Grok CLI health check: {error}")),
                None,
                false,
            );
        }
    };
    let (environment, mut probe_env) = command_environments(&command);
    // v1 grokProbeEnvironment: suppress probe-time updater consoles and scrub OCX_*/OPENCODEX_*
    // variables so probes run strictly inside GOAT 2's active isolated GROK_HOME slot.
    probe_env.retain(|name, _| !name.starts_with("OCX_") && !name.starts_with("OPENCODEX_"));
    probe_env.insert("GROK_DISABLE_AUTOUPDATER".into(), "1".into());
    let api_key = environment
        .get(GROK_API_KEY_ENV)
        .map(|k| k.trim())
        .filter(|k| !k.is_empty())
        .is_some();
    let binary = command.program.to_string_lossy();
    let (program, version_result) = probe_version(
        cli_candidates(&command.program, &probe_env),
        &probe_env,
        &config.sensitive_env,
        Some(&spawn_cwd),
        resolve_provider_probe_timeout("grok", VERSION_PROBE_TIMEOUT_MS, &environment),
    )
    .await;
    snapshot.binary_path = resolve_executable(&program, Some(&spawn_cwd), &probe_env)
        .map(|p| p.to_string_lossy().into_owned());
    let version_output = match version_result {
        Err(error) => {
            let failure = classify_spawn_failure(&error, Some(&spawn_cwd), &binary, &probe_env);
            let missing = failure == SpawnFailure::Missing;
            return snapshot.build(
                !missing,
                missing.then_some(ServerProviderCli::Missing),
                None,
                ServerProviderState::Error,
                unknown(),
                Some(if missing {
                    with_login_shell_path_note(
                        "Grok CLI (`grok`) is not installed or not on PATH.",
                        &environment,
                    )
                } else {
                    spawn_failure_message_with_homes(
                        failure,
                        Some(&spawn_cwd),
                        &binary,
                        &probe_homes(&environment),
                    )
                    .unwrap_or_else(|| "Failed to execute Grok CLI health check.".into())
                }),
                None,
                false,
            );
        }
        Ok(None) => {
            return snapshot.build(
                true,
                None,
                None,
                ServerProviderState::Error,
                unknown(),
                Some("Grok CLI is installed but timed out while running `grok --version`.".into()),
                None,
                false,
            );
        }
        Ok(Some(output)) => output,
    };
    let version = parse_cli_version_result(&version_output);
    if version_output.code != 0 {
        return snapshot.build(
            true,
            Some(ServerProviderCli::Present),
            version,
            ServerProviderState::Error,
            unknown(),
            Some(
                goat2_engine_api::cli::node_startup_cause(&version_output.stderr)
                    .unwrap_or_else(|| "Grok CLI is installed but failed to run.".into()),
            ),
            None,
            false,
        );
    }

    // `grok models` reports login state and model slugs without starting the agent.
    let models_timeout =
        resolve_provider_probe_timeout("grok", AUTH_PROBE_TIMEOUT_MS, &environment);
    let mut cli_models = probe_grok_models(&program, &probe_env, models_timeout).await;
    // An expired access token prints the logged-out line, then the CLI refreshes it in the same
    // process. Probing again after that process exited tells a refresh from a real logout.
    if cli_models.authenticated == Some(false) && !api_key {
        let recheck = probe_grok_models(&program, &probe_env, models_timeout).await;
        if recheck.authenticated.is_some() {
            cli_models = recheck;
        }
    }
    let active_slot = command
        .env
        .iter()
        .rev()
        .find(|(k, _)| k == crate::agents::grok_slots::GROK_SLOT_NAMESPACE_ENV)
        .map(|(_, v)| {
            if v == crate::agents::grok_slots::GROK_LEGACY_SUB_KEYCHAIN_NAMESPACE {
                crate::agents::grok_slots::GrokAuthSlot::LegacySub
            } else {
                crate::agents::grok_slots::GrokAuthSlot::Unified
            }
        })
        .unwrap_or_default();
    let active_slot_status = factory.flavor().grok_auth().map(|grok_auth| {
        let instance_id = config.instance_id.as_deref().unwrap_or("grok");
        grok_auth.slot_status(active_slot, instance_id)
    });
    let mut auth = if api_key {
        ServerProviderAuth {
            auth_type: Some("api_key".into()),
            label: Some("xAI API key".into()),
            profile_id: Some(active_slot.id().into()),
            ..auth_status(ServerProviderAuthStatus::Authenticated)
        }
    } else {
        match cli_models.authenticated {
            Some(true) => ServerProviderAuth {
                auth_type: Some("cached_token".into()),
                label: active_slot_status
                    .as_ref()
                    .and_then(|s| s.account_label.clone())
                    .or_else(|| {
                        active_slot_status
                            .as_ref()
                            .map(|_| active_slot.label().into())
                    })
                    .or_else(|| Some("Grok account".into())),
                email: active_slot_status
                    .as_ref()
                    .and_then(|s| s.account_email.clone()),
                profile_id: active_slot_status.as_ref().map(|_| active_slot.id().into()),
                ..auth_status(ServerProviderAuthStatus::Authenticated)
            },
            Some(false) => ServerProviderAuth {
                profile_id: active_slot_status.as_ref().map(|_| active_slot.id().into()),
                ..auth_status(ServerProviderAuthStatus::Unauthenticated)
            },
            None => ServerProviderAuth {
                profile_id: active_slot_status.as_ref().map(|_| active_slot.id().into()),
                ..unknown()
            },
        }
    };
    if let Some(grok_auth) = factory.flavor().grok_auth() {
        let instance_id = config.instance_id.as_deref().unwrap_or("grok");
        let slot_signed_in = active_slot_status.as_ref().is_some_and(|s| s.signed_in);
        auth.can_logout = Some(grok_auth.has_key(instance_id) || slot_signed_in);
    }
    if !api_key
        && auth.status == ServerProviderAuthStatus::Unauthenticated
        && let Some(slot_auth) = xai_legacy_slot_auth(active_slot, active_slot_status.as_ref())
    {
        auth = ServerProviderAuth {
            can_logout: auth.can_logout,
            ..slot_auth
        };
    }

    // Deduplicate grok / cursor-agent / agent symlinks by canonical realpath + SHA-256 and detect
    // stale `~/.grok/bin/grok` version drift without touching `acp_initialize_only`.
    // A configured path has no PATH contenders. A fallback already tested all
    // earlier candidates. Never run those failed shims again with slot credentials.
    let drift_note = if command.program.file_name() == Some(command.program.as_os_str())
        && cli_candidates(&command.program, &probe_env).next().as_ref() == Some(&program)
    {
        probe_grok_binary_drift(
            snapshot.binary_path.as_deref(),
            version.as_deref(),
            &super::support::version_environment(&probe_env, &config.sensitive_env),
            resolve_provider_probe_timeout("grok", VERSION_PROBE_TIMEOUT_MS, &environment),
        )
        .await
    } else {
        None
    };

    let acp_args = GROK_PROBE_ACP_ARGS.map(str::to_owned);
    let acp = tokio::time::timeout(
        resolve_provider_probe_timeout("grok", GROK_ACP_INITIALIZE_TIMEOUT_MS, &environment),
        acp_initialize_only(
            &program,
            &acp_args,
            &probe_env,
            Some(&spawn_cwd),
            grok_initialize_params(),
        ),
    );
    let machine_skills = super::machine_skills(factory, config, &program);
    let (acp, skills) = tokio::join!(acp, machine_skills);
    snapshot.skills = skills;
    let (acp_failed, acp_models) = match acp {
        Ok(Ok(initialized)) => (
            false,
            grok_models_from_model_state(session_model_state_from_initialize(&initialized)),
        ),
        _ => (true, Vec::new()),
    };
    let discovered = if acp_models.is_empty() {
        cli_models.models
    } else {
        acp_models
    };
    let live_catalog = !discovered.is_empty();
    let models = if discovered.is_empty() {
        fallback
    } else {
        grok_models_from_settings(&config.custom_models, discovered.clone())
    };
    // The registry replaces cached models on a ready probe, so a fallback-only list must not be ready.
    let incomplete = if acp_failed {
        Some("Grok CLI is installed but ACP initialize failed. Model options may be incomplete.")
    } else if discovered.is_empty() {
        Some("Grok CLI did not list any models. Model options may be incomplete.")
    } else {
        None
    };
    if auth.status == ServerProviderAuthStatus::Unauthenticated {
        return snapshot.build(
            true,
            Some(ServerProviderCli::Present),
            version,
            ServerProviderState::Error,
            auth,
            Some(
                "Grok CLI is installed but not logged in. Add an xAI API key, or run `grok login`."
                    .into(),
            ),
            Some(models),
            live_catalog,
        );
    }
    let final_message = match (incomplete.map(str::to_owned), drift_note) {
        (Some(inc), Some(drift)) => Some(format!("{inc} {drift}")),
        (Some(inc), None) => Some(inc),
        (None, Some(drift)) => Some(drift),
        (None, None) => None,
    };
    snapshot.build(
        true,
        Some(ServerProviderCli::Present),
        version,
        if incomplete.is_some() {
            ServerProviderState::Warning
        } else {
            ServerProviderState::Ready
        },
        auth,
        final_message,
        Some(models),
        live_catalog,
    )
}

async fn probe_grok_binary_drift(
    resolved_binary: Option<&str>,
    resolved_version: Option<&str>,
    probe_env: &BTreeMap<String, String>,
    timeout: Duration,
) -> Option<String> {
    use crate::agents::grok_probe_diag::{deduplicate_grok_candidates, discover_grok_candidates};
    if let Some(bin) = resolved_binary {
        let name = Path::new(bin)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let name = name.strip_suffix(".exe").unwrap_or(name);
        if !matches!(name, "grok" | "cursor-agent" | "agent") {
            return None;
        }
    }
    let user_home = probe_env
        .get("HOME")
        .or_else(|| probe_env.get("USERPROFILE"))
        .map(PathBuf::from);
    let mut candidates = discover_grok_candidates(
        crate::probe::support::env_get(probe_env, "PATH").map(String::as_str),
        user_home.as_deref(),
    );
    if candidates.len() <= 1 {
        return None;
    }
    let active_canonical = resolved_binary.and_then(|p| std::fs::canonicalize(p).ok());
    let mut version_by_canonical: BTreeMap<PathBuf, Option<String>> = BTreeMap::new();
    for candidate in &mut candidates {
        let Ok(canon) = std::fs::canonicalize(&candidate.path) else {
            continue;
        };
        if active_canonical.as_ref() == Some(&canon) && resolved_version.is_some() {
            let ver = resolved_version.map(str::to_owned);
            version_by_canonical.insert(canon, ver.clone());
            candidate.version_output = ver;
            continue;
        }
        if let Some(cached) = version_by_canonical.get(&canon) {
            candidate.version_output = cached.clone();
            continue;
        }
        let ver = match spawn_and_collect(
            &candidate.path,
            &["--version".to_owned()],
            probe_env,
            None,
            timeout.min(Duration::from_secs(3)),
        )
        .await
        {
            Ok(Some(out)) if out.code == 0 => parse_cli_version_result(&out),
            _ => None,
        };
        version_by_canonical.insert(canon, ver.clone());
        candidate.version_output = ver;
    }
    tokio::time::timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || {
            deduplicate_grok_candidates(candidates).drift_summary()
        }),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .flatten()
}

/// The legacy subscription slot signed in with the xAI account itself (GOAT 2's own device
/// sign-in wrote its `auth.json`): the CLI's account check may know only the unified account
/// system, so its "logged out" does not cover this slot.
fn xai_legacy_slot_auth(
    active_slot: crate::agents::grok_slots::GrokAuthSlot,
    status: Option<&crate::agents::grok_slots::SlotAuthStatus>,
) -> Option<ServerProviderAuth> {
    let status = status.filter(|s| {
        active_slot == crate::agents::grok_slots::GrokAuthSlot::LegacySub
            && s.slot == active_slot
            && s.xai_signed_in
    })?;
    Some(ServerProviderAuth {
        auth_type: Some("cached_token".into()),
        label: status
            .account_label
            .clone()
            .or_else(|| Some(active_slot.label().into())),
        email: status.account_email.clone(),
        profile_id: Some(active_slot.id().into()),
        ..auth_status(ServerProviderAuthStatus::Authenticated)
    })
}

#[cfg(test)]
#[path = "probe_grok_tests.rs"]
mod tests;
