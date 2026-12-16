//! v1 provider-pi/src/server/status.ts:118-158,193-215,295-360,472-510; commands.ts:1-100.
use super::session::{Client, PiProfile, base_launch, spawn, spawn_discovery};
use crate::catalog::{
    ProbeCatalog, ProbeCatalogUpdate, ProviderSkill, ProviderSlashCommand, SlashCommandInput,
};
use crate::jsonl::CallError;
use crate::process::{ChildProcess, Launch};
use goat2_contracts::{
    ModelCapabilities, ModelInputModalities, ProviderOptionChoice, ProviderOptionDescriptor,
    ProviderOptionRole, ProviderProbeResult, ServerProviderAuth, ServerProviderAuthStatus,
    ServerProviderCli, ServerProviderModel, ServerProviderState,
};
use goat2_engine_api::EngineError;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    process::ExitStatus,
    time::Duration,
};
use tokio::io::AsyncReadExt;

/// v1 status.ts:77 `PI_RPC_DISCOVERY_TIMEOUT_MS`.
const PI_RPC_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(30);
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_VERSION_SCAN_BYTES: usize = 64 * 1024;
const MAX_VERSION_LEN: usize = 64;

fn trim_non_empty(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Strip ANSI CSI escape sequences before scanning CLI output for a version token.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if ('\x40'..='\x7e').contains(&c) {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

/// Extract a bounded semver token matching GOAT v1 `parseGenericCliVersion`
/// (`packages/provider-core/src/server/snapshotProbe.ts:222-228 @ 916b5ccc1b2`). Never relays arbitrary
/// diagnostics, ANSI sequences, or secrets as a provider version.
pub(crate) fn parse_cli_version(text: &str) -> Option<String> {
    let bounded = match text
        .char_indices()
        .take_while(|(i, _)| *i < MAX_VERSION_SCAN_BYTES)
        .last()
    {
        Some((i, c)) => &text[..i + c.len_utf8()],
        None => return None,
    };
    let clean = strip_ansi(bounded);
    let bytes = clean.as_bytes();
    let is_before_edge =
        |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-');
    let is_after_edge = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-');
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'-';

    let mut i = 0;
    while i < bytes.len() {
        if i > 0 && is_before_edge(bytes[i - 1]) {
            i += 1;
            continue;
        }
        let mut cursor = i;
        if matches!(bytes.get(cursor), Some(b'v' | b'V')) {
            cursor += 1;
        }
        let ver_start = cursor;
        let mut ok = true;
        for part in 0..3 {
            let start = cursor;
            while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                cursor += 1;
            }
            if cursor == start {
                ok = false;
                break;
            }
            if part < 2 {
                if bytes.get(cursor) != Some(&b'.') {
                    ok = false;
                    break;
                }
                cursor += 1;
            }
        }
        if !ok {
            i += 1;
            continue;
        }
        if bytes.get(cursor) == Some(&b'-') {
            let mut sub = cursor + 1;
            let valid = loop {
                let seg_start = sub;
                while sub < bytes.len() && is_ident(bytes[sub]) {
                    sub += 1;
                }
                if sub == seg_start {
                    break false;
                }
                if bytes.get(sub) == Some(&b'.') && bytes.get(sub + 1).is_some_and(|&b| is_ident(b))
                {
                    sub += 1;
                } else {
                    break true;
                }
            };
            if valid {
                cursor = sub;
            }
        }
        if bytes.get(cursor) == Some(&b'+') {
            let mut sub = cursor + 1;
            let valid = loop {
                let seg_start = sub;
                while sub < bytes.len() && is_ident(bytes[sub]) {
                    sub += 1;
                }
                if sub == seg_start {
                    break false;
                }
                if bytes.get(sub) == Some(&b'.') && bytes.get(sub + 1).is_some_and(|&b| is_ident(b))
                {
                    sub += 1;
                } else {
                    break true;
                }
            };
            if valid {
                cursor = sub;
            }
        }
        let after_blocked = bytes.get(cursor).is_some_and(|&b| is_after_edge(b));
        let dotted_word = bytes.get(cursor) == Some(&b'.')
            && bytes
                .get(cursor + 1)
                .is_some_and(|&b| b.is_ascii_alphanumeric());
        if !after_blocked && !dotted_word {
            let candidate = &clean[ver_start..cursor];
            if !candidate.is_empty() && candidate.len() <= MAX_VERSION_LEN {
                return Some(candidate.to_owned());
            }
        }
        i += 1;
    }
    None
}

/// Extract a bounded version token from stdout, falling back to stderr; return `None` if absent.
pub(crate) fn version_from_streams(stdout: &[u8], stderr: &[u8]) -> Option<String> {
    let out = String::from_utf8_lossy(&stdout[..stdout.len().min(MAX_VERSION_SCAN_BYTES)]);
    if let Some(version) = parse_cli_version(&out) {
        return Some(version);
    }
    let err = String::from_utf8_lossy(&stderr[..stderr.len().min(MAX_VERSION_SCAN_BYTES)]);
    parse_cli_version(&err)
}

enum VersionProbeOutput {
    Missing,
    Completed {
        status: ExitStatus,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    },
}

/// Run `<binary> --version` inside its own process group (`ChildProcess`), draining stdout and
/// stderr with a 64 KiB memory cap per stream so runaway output or hanging descendants cannot OOM
/// or escape teardown on timeout.
async fn run_version_probe(
    binary: &Path,
    env: &std::collections::BTreeMap<String, String>,
    timeout: Duration,
) -> Result<VersionProbeOutput, EngineError> {
    let mut launch = Launch::new(binary).arg("--version").without_host_identity();
    launch.env_remove_prefixes.push("CODEX_".into());
    // The instance's own environment (EngineFactory::probe_instance), filtered against host keys.
    launch.env_set.extend(
        env.iter()
            .filter(|(k, _)| {
                !k.starts_with("GOAT_")
                    && !k.starts_with("T3CODE_")
                    && !k.starts_with("CODEX_")
                    && !goat2_engine_api::process::is_host_runtime_env_key(k)
                    && !k.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE")
            })
            .map(|(k, v)| (k.into(), v.into())),
    );
    goat2_engine_api::cli::scrub_probe_credentials(&mut launch.env_set, &mut launch.env_remove);
    launch.kill_grace = Duration::from_millis(500);
    let mut child = match ChildProcess::spawn(&launch) {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(VersionProbeOutput::Missing);
        }
        Err(e) => return Err(EngineError::Unavailable(e.to_string())),
    };
    child.take_stdin();
    let stdout_pipe = child.take_stdout();
    let read_and_wait = async {
        let mut stdout_buf = Vec::new();
        let read_stdout = async {
            if let Some(mut stdout) = stdout_pipe {
                let mut chunk = [0u8; 4096];
                loop {
                    match stdout.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let remaining = MAX_VERSION_SCAN_BYTES.saturating_sub(stdout_buf.len());
                            if remaining > 0 {
                                stdout_buf.extend_from_slice(&chunk[..n.min(remaining)]);
                            }
                        }
                    }
                }
            }
        };
        let ((), status) = tokio::join!(read_stdout, child.wait());
        status.map(|status| (status, stdout_buf))
    };
    let (status, stdout) = match tokio::time::timeout(timeout, read_and_wait).await {
        Ok(Ok(done)) => {
            // Reap/kill any stray descendants and join ChildProcess's 64 KiB bounded stderr tail.
            child.shutdown().await;
            done
        }
        Ok(Err(e)) => {
            child.terminate_group().await;
            return Err(EngineError::Unavailable(e.to_string()));
        }
        Err(_) => {
            child.terminate_group().await;
            return Err(EngineError::Transport("Pi version probe timed out".into()));
        }
    };
    let stderr = child.stderr_tail().into_bytes();
    Ok(VersionProbeOutput::Completed {
        status,
        stdout,
        stderr,
    })
}

/// Discovery is the only Pi launch that may be repeated. Its first request
/// reads state, with no session, memory, MCP credentials or caller arguments.
struct Discovery {
    program: PathBuf,
    version: Option<String>,
    child: ChildProcess,
    client: Client,
    state: Value,
}

async fn connect(
    mut launch: Launch,
    profile: PiProfile,
    env: &BTreeMap<String, String>,
    candidates: impl Iterator<Item = PathBuf>,
) -> Result<Option<Discovery>, EngineError> {
    // Share the original version and RPC budgets across all candidates.
    let deadline = tokio::time::Instant::now() + VERSION_TIMEOUT + PI_RPC_DISCOVERY_TIMEOUT;
    let mut candidates = candidates.peekable();
    while let Some(program) = candidates.next() {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(EngineError::Transport("Pi discovery timed out".into()));
        }
        let timeout = remaining.min(VERSION_TIMEOUT);
        let (status, stdout, stderr) = match run_version_probe(&program, env, timeout).await {
            Ok(VersionProbeOutput::Missing) if candidates.peek().is_some() => continue,
            Ok(VersionProbeOutput::Missing) => return Ok(None),
            Err(EngineError::Unavailable(_)) if candidates.peek().is_some() => continue,
            Err(error) => return Err(error),
            Ok(VersionProbeOutput::Completed {
                status,
                stdout,
                stderr,
            }) => (status, stdout, stderr),
        };
        if !status.success() {
            let diagnostic = String::from_utf8_lossy(&stderr);
            if super::failure::category(&diagnostic).is_none() && candidates.peek().is_some() {
                continue;
            }
            return Err(EngineError::Unavailable(
                goat2_engine_api::cli::node_startup_cause(&diagnostic).unwrap_or_else(|| {
                    format!("{} version command failed ({status})", profile.binary())
                }),
            ));
        }
        let version = version_from_streams(&stdout, &stderr);
        launch.program = program.clone();
        let (mut child, client, empty) = match spawn_discovery(&launch) {
            Err(EngineError::Unavailable(_)) if candidates.peek().is_some() => continue,
            other => other?,
        };
        let error =
            match tokio::time::timeout_at(deadline, client.call(json!({"type":"get_state"}))).await
            {
                Ok(Ok(state)) => {
                    return Ok(Some(Discovery {
                        program,
                        version,
                        child,
                        client,
                        state,
                    }));
                }
                Ok(Err(error)) => error,
                Err(_) => CallError::Timeout(PI_RPC_DISCOVERY_TIMEOUT),
            };
        client.close_input().await;
        let exit = child.shutdown().await;
        if matches!(error, CallError::Transport(_)) && exit.failed_before_output(empty).await {
            let diagnostic = child.stderr_tail();
            if super::failure::category(&diagnostic).is_none() && candidates.peek().is_some() {
                continue;
            }
            if let Some(cause) = goat2_engine_api::cli::node_startup_cause(&diagnostic) {
                return Err(EngineError::Transport(cause));
            }
        }
        return Err(EngineError::Transport(super::session::call_reason(&error)));
    }
    Ok(None)
}

/// A real session can carry instructions in argv. OmO can send a command
/// before get_state, and text generation can start with the user's prompt.
/// Select once using a disposable, offline client when PATH is ambiguous.
pub(super) async fn preflight(
    launch: &mut Launch,
    profile: PiProfile,
    instance: Option<&goat2_engine_api::LaunchSpec>,
    gate: Option<&dyn goat2_engine_api::SendGate>,
) -> Result<(), EngineError> {
    let mut candidates = launch.cli_candidates().peekable();
    let Some(first) = candidates.next() else {
        return Err(EngineError::Unavailable(format!(
            "{} CLI was not found",
            profile.binary()
        )));
    };
    if candidates.peek().is_none() {
        launch.program = first;
        return Ok(());
    }
    // Do not start even a disposable client if the gate is already closed.
    // The caller takes a fresh permit for the real spawn, after this check.
    if let Some(gate) = gate {
        drop(gate.acquire().await.map_err(|_| {
            EngineError::NotAllowed(goat2_engine_api::SEND_REFUSED_MEMORY_WITHDRAWN.into())
        })?);
    }
    let default_env = BTreeMap::new();
    let env = instance.map_or(&default_env, |spec| &spec.env);
    let mut check = discovery_launch(&first, profile, env);
    goat2_engine_api::cli::scrub_probe_credentials(&mut check.env_set, &mut check.env_remove);
    check.cwd = launch.cwd.clone();
    check
        .args
        .extend(["--no-extensions".into(), "--no-tools".into()]);
    let Some(mut selected) = connect(
        check,
        profile,
        env,
        std::iter::once(first).chain(candidates),
    )
    .await?
    else {
        return Err(EngineError::Unavailable(format!(
            "{} executable not found",
            profile.binary()
        )));
    };
    selected.client.close_input().await;
    selected.child.shutdown().await;
    launch.program = selected.program;
    Ok(())
}

/// The machine probe. Its lists come from `get_commands`; a failed command read lists only
/// /compact (status.ts:211-213,296,312-313), a missing CLI reports none.
pub(super) async fn probe(
    binary: &Path,
    profile: PiProfile,
    env: &BTreeMap<String, String>,
) -> Result<(ProviderProbeResult, ProbeCatalogUpdate, PathBuf), EngineError> {
    let checked_at = super::events::now();
    let launch = discovery_launch(binary, profile, env);
    let candidates = launch.cli_candidates();
    let Some(Discovery {
        program,
        version,
        mut child,
        client,
        state,
    }) = connect(launch, profile, env, candidates).await?
    else {
        let missing = ProviderProbeResult {
            slash_commands: None,
            skills: None,
            installed: false,
            version: None,
            installed_version: None,
            cli: Some(ServerProviderCli::Missing),
            binary_path: trim_non_empty(&binary.display().to_string()),
            status: ServerProviderState::Error,
            auth: ServerProviderAuth::with_status(ServerProviderAuthStatus::Unknown),
            models: vec![default_model(profile)],
            catalog_freshness: None,
            catalog_fetched_at: None,
            checked_at,
            message: Some(format!("{} executable not found", profile.binary())),
        };
        return Ok((missing, ProbeCatalogUpdate::Unchanged, binary.to_owned()));
    };
    let inventory = async {
        let inventory = client.call(json!({"type":"get_available_models"})).await?;
        let commands = client.call(json!({"type":"get_commands"})).await.ok();
        Ok::<_, crate::jsonl::CallError>((inventory, commands))
    }
    .await;
    client.close_input().await;
    child.shutdown().await;
    let (inventory, commands) =
        inventory.map_err(|e| EngineError::Transport(super::session::call_reason(&e)))?;
    let parsed = parse_models(&inventory, &state)?;
    let probe = inventory_probe(&program, profile, version, checked_at, parsed);
    Ok((
        probe,
        ProbeCatalogUpdate::Listed(parse_commands(commands.as_ref())),
        program,
    ))
}

fn inventory_probe(
    binary: &Path,
    profile: PiProfile,
    version: Option<String>,
    checked_at: String,
    parsed: Vec<ServerProviderModel>,
) -> ProviderProbeResult {
    let authenticated = !parsed.is_empty();
    let auth = ServerProviderAuth::with_status(if authenticated {
        ServerProviderAuthStatus::Authenticated
    } else {
        ServerProviderAuthStatus::Unauthenticated
    });
    let mut models = vec![default_model(profile)];
    models.extend(parsed);
    ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed: true,
        version,
        installed_version: None,
        cli: Some(ServerProviderCli::Present),
        binary_path: trim_non_empty(&binary.display().to_string()),
        status: if authenticated {
            ServerProviderState::Ready
        } else {
            ServerProviderState::Warning
        },
        auth,
        models,
        catalog_freshness: None,
        catalog_fetched_at: None,
        checked_at,
        // v1 provider-pi/src/server/status.ts:691, with the login command for each profile.
        message: (!authenticated).then(|| {
            let (login, key) = match profile {
                PiProfile::Pi => ("/login", "set ANTHROPIC_API_KEY or OPENAI_API_KEY in your environment"),
                PiProfile::Omo => ("/login <provider>", "add a provider key to ~/.omo/agent/auth.json"),
            };
            format!(
                "Run {} in a terminal and enter {login} to sign in with a subscription. To use an API key, {key}.",
                profile.binary()
            )
        }),
    }
}

fn discovery_launch(
    binary: &Path,
    profile: PiProfile,
    env: &std::collections::BTreeMap<String, String>,
) -> crate::process::Launch {
    let mut launch = base_launch(binary.to_path_buf(), profile);
    // As the session start (session.rs): a caller-provided GOAT_*, T3CODE_*, or host-runtime
    // name never reaches Pi, so no instance setting can stand in for GOAT's MCP credentials,
    // host wiring, or gates.
    launch.env_set.extend(
        env.iter()
            .filter(|(k, _)| {
                !k.starts_with("GOAT_")
                    && !k.starts_with("T3CODE_")
                    && !goat2_engine_api::process::is_host_runtime_env_key(k)
                    && !k.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE")
            })
            .map(|(k, v)| (k.into(), v.into())),
    );
    launch.args.extend([
        "--mode".into(),
        "rpc".into(),
        "--no-session".into(),
        "--offline".into(),
    ]);
    launch
}

/// One folder's lists: `get_commands` from Pi started in that folder, within 30 s; any failure
/// fails the folder (v1 status.ts:325-360).
pub(super) async fn discover_commands_for_cwd(
    binary: &Path,
    profile: PiProfile,
    env: &std::collections::BTreeMap<String, String>,
    cwd: &Path,
) -> Result<ProbeCatalog, EngineError> {
    let mut launch = discovery_launch(binary, profile, env);
    launch.cwd = Some(cwd.to_path_buf());
    let (mut child, client, _inbound) = spawn(&launch)?;
    let commands = tokio::time::timeout(
        PI_RPC_DISCOVERY_TIMEOUT,
        client.call(json!({"type":"get_commands"})),
    )
    .await;
    client.close_input().await;
    child.shutdown().await;
    match commands {
        Ok(Ok(data)) => Ok(parse_commands(Some(&data))),
        Ok(Err(error)) => Err(EngineError::Transport(super::session::call_reason(&error))),
        Err(_) => Err(EngineError::Transport(
            "Pi command discovery timed out".into(),
        )),
    }
}

/// commands.ts:4-9: get_commands omits TUI builtins, so GOAT offers /compact (mapped to RPC compact).
fn pi_compact() -> ProviderSlashCommand {
    ProviderSlashCommand {
        name: "compact".into(),
        description: Some("Summarize the conversation and reduce context usage".into()),
        input: Some(SlashCommandInput {
            hint: "Optional instructions".into(),
        }),
    }
}

/// commands.ts:97-100: a trimmed, non-empty string field.
fn record_string(value: Option<&Value>, key: &str) -> Option<String> {
    let text = value?.get(key)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// commands.ts:37-43.
fn normalize_skill_scope(scope: Option<String>) -> Option<String> {
    let scope = scope?;
    Some(match scope.trim().to_lowercase().as_str() {
        "global" | "personal" => "user".into(),
        "workspace" | "local" => "project".into(),
        _ => scope,
    })
}

/// commands.ts:26-30,45-91: `source: "skill"` entries are skills (`skill:` prefix dropped); the
/// rest are slash commands after /compact, which replaces any engine `compact`.
fn parse_commands(data: Option<&Value>) -> ProbeCatalog {
    let mut catalog = ProbeCatalog {
        skills: Vec::new(),
        slash_commands: vec![pi_compact()],
    };
    let Some(commands) = data
        .and_then(|data| data.get("commands"))
        .and_then(Value::as_array)
    else {
        return catalog;
    };
    for command in commands {
        let Some(command_name) = record_string(Some(command), "name") else {
            continue;
        };
        let description = record_string(Some(command), "description");
        if record_string(Some(command), "source").as_deref() == Some("skill") {
            let name = command_name
                .strip_prefix("skill:")
                .unwrap_or(&command_name)
                .to_owned();
            if name.is_empty() {
                continue;
            }
            let source_info = command.get("sourceInfo");
            let interface = command.get("interface");
            let first = |key: &str, sources: [Option<&Value>; 3]| {
                sources
                    .into_iter()
                    .find_map(|source| record_string(source, key))
            };
            catalog.skills.push(ProviderSkill {
                path: first("path", [source_info, Some(command), None])
                    .unwrap_or_else(|| format!("pi:skill:{name}")),
                scope: normalize_skill_scope(
                    record_string(source_info, "scope")
                        .or_else(|| record_string(Some(command), "location")),
                ),
                display_name: first("displayName", [Some(command), source_info, interface]),
                short_description: first(
                    "shortDescription",
                    [Some(command), source_info, interface],
                ),
                name,
                description,
                enabled: true,
                user_invocation_only: None,
                user_invocable: None,
            });
            continue;
        }
        if command_name != "compact" {
            catalog.slash_commands.push(ProviderSlashCommand {
                name: command_name,
                description,
                input: None,
            });
        }
    }
    catalog
}

fn default_model(profile: PiProfile) -> ServerProviderModel {
    ServerProviderModel {
        slug: "default".into(),
        name: match profile {
            PiProfile::Pi => "Pi default",
            PiProfile::Omo => "OmO default",
        }
        .into(),
        short_name: None,
        sub_provider: None,
        aliases: None,
        badge: None,
        is_custom: false,
        is_default: None,
        is_legacy: None,
        supports_text_generation: None,
        capabilities: Some(model_capabilities(&Value::Null, None)),
    }
}

fn parse_models(inventory: &Value, state: &Value) -> Result<Vec<ServerProviderModel>, EngineError> {
    let models = inventory
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| EngineError::Transport("invalid Pi model inventory".into()))?;
    let mut seen = HashSet::new();
    let mut parsed = Vec::new();
    for model in models {
        let provider = model
            .get("provider")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| EngineError::Transport("invalid Pi model provider".into()))?;
        let id = model
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| EngineError::Transport("invalid Pi model id".into()))?;
        let slug = format!("{provider}/{id}");
        if seen.insert(slug.clone()) {
            parsed.push(ServerProviderModel {
                name: model
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or(&slug)
                    .into(),
                slug,
                short_name: None,
                sub_provider: Some(provider.into()),
                aliases: None,
                badge: None,
                is_custom: false,
                is_default: None,
                is_legacy: None,
                supports_text_generation: None,
                capabilities: Some(model_capabilities(
                    model,
                    if state
                        .get("model")
                        .and_then(|m| m.get("provider"))
                        .and_then(Value::as_str)
                        == Some(provider)
                        && state
                            .get("model")
                            .and_then(|m| m.get("id"))
                            .and_then(Value::as_str)
                            == Some(id)
                    {
                        state.get("thinkingLevel").and_then(Value::as_str)
                    } else {
                        None
                    },
                )),
            });
        }
    }
    Ok(parsed)
}

const THINKING_LEVELS: [(&str, &str); 7] = [
    ("off", "Off"),
    ("minimal", "Minimal"),
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "Extra High"),
    ("max", "Max"),
];

fn select(
    id: &str,
    label: &str,
    options: Vec<ProviderOptionChoice>,
    current: Option<&str>,
    role: Option<ProviderOptionRole>,
) -> ProviderOptionDescriptor {
    ProviderOptionDescriptor::Select {
        id: id.into(),
        label: label.into(),
        description: None,
        options,
        current_value: current.map(str::to_owned),
        prompt_injected_values: None,
        role,
    }
}

fn choice(id: &str, label: &str, description: Option<&str>, default: bool) -> ProviderOptionChoice {
    ProviderOptionChoice {
        id: id.into(),
        label: label.into(),
        description: description.map(str::to_owned),
        is_default: default.then_some(true),
    }
}

fn model_capabilities(model: &Value, default_level: Option<&str>) -> ModelCapabilities {
    let advertised = model
        .get("supportedThinkingLevels")
        .and_then(Value::as_array);
    let map = model.get("thinkingLevelMap").and_then(Value::as_object);
    let levels: Vec<_> = THINKING_LEVELS
        .iter()
        .enumerate()
        .filter(|(_, (id, _))| {
            if let Some(advertised) = advertised {
                return advertised.iter().any(|value| value.as_str() == Some(id));
            }
            if model.get("reasoning").and_then(Value::as_bool) != Some(true) {
                return false;
            }
            let mapped = map.and_then(|map| map.get(*id));
            if mapped.is_some_and(Value::is_null) {
                return false;
            }
            !matches!(*id, "xhigh" | "max") || mapped.is_some()
        })
        .collect();
    let default_index = default_level
        .and_then(|level| THINKING_LEVELS.iter().position(|(id, _)| *id == level))
        .and_then(|requested| {
            levels
                .iter()
                .find(|(index, _)| *index >= requested)
                .or_else(|| levels.iter().rev().find(|(index, _)| *index < requested))
        })
        .map(|(index, _)| *index);
    let mut descriptors = Vec::new();
    if !levels.is_empty() {
        descriptors.push(select(
            "thinking",
            "Thinking",
            levels
                .iter()
                .map(|(index, (id, label))| choice(id, label, None, Some(*index) == default_index))
                .collect(),
            None,
            Some(ProviderOptionRole::Reasoning),
        ));
    }
    if let Some(tiers) = model.get("serviceTiers").and_then(Value::as_array) {
        let mut seen = HashSet::from(["default"]);
        let mut options = vec![choice("default", "Standard", None, true)];
        for tier in tiers {
            if options.len() > 64 {
                break;
            }
            let Some(id) = tier
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
            else {
                continue;
            };
            if !seen.insert(id) {
                continue;
            }
            let label = tier
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or(id);
            let description = tier
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty());
            options.push(choice(id, label, description, false));
        }
        if options.len() > 1 {
            descriptors.push(select(
                "serviceTier",
                "Service Tier",
                options,
                Some("default"),
                None,
            ));
        }
    }
    let context_window_tokens = model
        .get("contextWindow")
        .or_else(|| model.get("context"))
        .and_then(Value::as_u64);
    let max_output_tokens = model
        .get("maxTokens")
        .or_else(|| model.get("maxOutputTokens"))
        .and_then(Value::as_u64);
    let input_modalities = {
        let mut image = model.get("images").and_then(Value::as_bool).filter(|v| *v);
        let mut audio = None;
        let mut video = None;
        let mut pdf = None;
        if let Some(inputs) = model.get("input").and_then(Value::as_array) {
            for item in inputs.iter().filter_map(Value::as_str) {
                match item.to_ascii_lowercase().as_str() {
                    "image" | "images" => image = Some(true),
                    "audio" => audio = Some(true),
                    "video" => video = Some(true),
                    "pdf" | "document" => pdf = Some(true),
                    _ => {}
                }
            }
        }
        if image.is_some() || audio.is_some() || video.is_some() || pdf.is_some() {
            Some(ModelInputModalities {
                image,
                audio,
                video,
                pdf,
            })
        } else {
            None
        }
    };
    let supports_reasoning = (!levels.is_empty()
        || model.get("reasoning").and_then(Value::as_bool) == Some(true))
    .then_some(true);
    let supports_fast_mode = descriptors
        .iter()
        .any(|d| matches!(d, ProviderOptionDescriptor::Select { id, .. } if id == "serviceTier"))
        .then_some(true);
    ModelCapabilities {
        option_descriptors: Some(descriptors),
        video_input: None,
        context_window_tokens,
        max_output_tokens,
        input_modalities,
        output_modalities: None,
        supports_reasoning,
        supports_adaptive_thinking: None,
        supports_fast_mode,
        supports_web_search: None,
        supports_multi_agent: None,
        retirement_at: None,
        upgrade_target_slug: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_from_streams_prefers_stdout_falls_back_to_stderr_and_drops_blank() {
        assert_eq!(
            version_from_streams(b" 0.73.1 \n", b"0.72.0\n").as_deref(),
            Some("0.73.1")
        );
        assert_eq!(
            version_from_streams(b"", b"  0.73.1\n").as_deref(),
            Some("0.73.1")
        );
        assert_eq!(
            version_from_streams(b"  \t\n", b"pi v0.73.1-beta.2+build.1\n").as_deref(),
            Some("0.73.1-beta.2+build.1")
        );
        // Diagnostics, ANSI colors, timestamps, and secrets on stderr must never be relayed raw.
        assert_eq!(
            version_from_streams(
                b"",
                b"2026-12-04T12:00:00Z WARN token=sk-secret-123\n\x1b[32m0.73.1\x1b[0m\n"
            )
            .as_deref(),
            Some("0.73.1")
        );
        assert_eq!(
            version_from_streams(b"", b"Error: Bearer sk-secret-12345\n"),
            None
        );
        assert_eq!(version_from_streams(b"", b"1.2.3.4"), None);
        assert_eq!(version_from_streams(b"", b"node_1.2.3"), None);
        let overlong = format!("0.73.1-{}", "a".repeat(70));
        assert_eq!(version_from_streams(b"", overlong.as_bytes()), None);
        assert_eq!(version_from_streams(b"", b""), None);
        assert_eq!(version_from_streams(b" \n\t ", b"  "), None);
    }

    #[test]
    fn empty_inventory_explains_how_to_sign_in_for_each_profile() {
        for (profile, command) in [(PiProfile::Pi, "pi"), (PiProfile::Omo, "omo")] {
            let probe = inventory_probe(Path::new(command), profile, None, String::new(), vec![]);
            assert_eq!(probe.auth.status, ServerProviderAuthStatus::Unauthenticated);
            assert_eq!(probe.status, ServerProviderState::Warning);
            let message = probe
                .message
                .expect("empty inventory needs sign-in guidance");
            assert!(message.contains(&format!("Run {command} in a terminal")));
            assert!(message.contains("/login"));
            assert!(message.contains("API key"));
        }
    }

    #[test]
    fn default_model_is_present_for_both_profiles() {
        for (profile, name) in [
            (PiProfile::Pi, "Pi default"),
            (PiProfile::Omo, "OmO default"),
        ] {
            let model = default_model(profile);
            assert_eq!(model.slug, "default");
            assert_eq!(model.name, name);
            assert_eq!(
                serde_json::to_value(model.capabilities).unwrap(),
                json!({"optionDescriptors":[]})
            );
        }
    }

    #[test]
    fn pi_model_capabilities_follow_inventory_and_active_state() {
        let models = parse_models(&json!({"models": [
            {"provider":"p", "id":"a", "reasoning":true, "thinkingLevelMap":{"low":null,"xhigh":"extra"}, "serviceTiers":[{"id":"fast","name":"Fast"}]},
            {"provider":"p", "id":"b", "supportedThinkingLevels":["high","low"]}
        ]}), &json!({"model":{"provider":"p","id":"a"},"thinkingLevel":"low"})).unwrap();
        assert_eq!(
            serde_json::to_value(&models[0].capabilities).unwrap(),
            json!({
                "optionDescriptors":[
                    {"id":"thinking","label":"Thinking","type":"select","role":"reasoning","options":[{"id":"off","label":"Off"},{"id":"minimal","label":"Minimal"},{"id":"medium","label":"Medium","isDefault":true},{"id":"high","label":"High"},{"id":"xhigh","label":"Extra High"}]},
                    {"id":"serviceTier","label":"Service Tier","type":"select","options":[{"id":"default","label":"Standard","isDefault":true},{"id":"fast","label":"Fast"}],"currentValue":"default"}
                ],
                "supportsReasoning": true,
                "supportsFastMode": true
            })
        );
        assert_eq!(
            serde_json::to_value(&models[1].capabilities).unwrap(),
            json!({
                "optionDescriptors":[{"id":"thinking","label":"Thinking","type":"select","role":"reasoning","options":[{"id":"low","label":"Low"},{"id":"high","label":"High"}]}],
                "supportsReasoning": true
            })
        );
    }

    #[test]
    fn pi_capabilities_handle_empty_explicit_levels_and_tier_validation() {
        let tiers: Vec<_> = (0..70).map(|i| json!({"id":format!("tier-{i}")})).collect();
        let model = json!({"reasoning":true, "supportedThinkingLevels":[],
            "serviceTiers":[null, {"id":""}, {"id":"default"}, {"id":"fast", "name":" ", "description":"desc"}, {"id":"fast", "name":"duplicate"}]});
        assert_eq!(
            serde_json::to_value(model_capabilities(&model, Some("high"))).unwrap(),
            json!({
                "optionDescriptors":[
                    {"id":"serviceTier","label":"Service Tier","type":"select","currentValue":"default", "options":[{"id":"default","label":"Standard","isDefault":true},{"id":"fast","label":"fast","description":"desc"}]}
                ],
                "supportsReasoning": true,
                "supportsFastMode": true
            })
        );
        assert_eq!(
            serde_json::to_value(model_capabilities(&json!({}), None)).unwrap(),
            json!({"optionDescriptors":[]})
        );
        let caps = model_capabilities(&json!({"serviceTiers":tiers}), None);
        let ProviderOptionDescriptor::Select { options, .. } = &caps.option_descriptors.unwrap()[0]
        else {
            panic!("expected select")
        };
        assert_eq!(options.len(), 65);
        assert_eq!(options.last().unwrap().id, "tier-63");
    }

    #[test]
    fn pi_thinking_default_clamps_up_then_down_and_rejects_unknown() {
        let model = json!({"supportedThinkingLevels":["high","low", "invalid", "low"]});
        for (input, expected) in [
            ("medium", Some("high")),
            ("max", Some("high")),
            ("unknown", None),
        ] {
            let caps = model_capabilities(&model, Some(input));
            let ProviderOptionDescriptor::Select { options, .. } =
                &caps.option_descriptors.unwrap()[0]
            else {
                panic!("expected select")
            };
            assert_eq!(
                options
                    .iter()
                    .filter(|o| o.is_default == Some(true))
                    .map(|o| o.id.as_str())
                    .next(),
                expected
            );
            assert_eq!(options.len(), 2);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn version_probe_runs_in_its_own_process_group() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("goat2-pi-probe-pgid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("pgid.txt");
        let script = dir.join("fake-pi");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\npgid=$(ps -o pgid= -p $$ | tr -d ' ')\nprintf '%s:%s' \"$$\" \"$pgid\" > '{}'\nexit 3\n",
                out.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = probe(&script, PiProfile::Pi, &std::collections::BTreeMap::new()).await;
        let recorded = std::fs::read_to_string(&out).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        let (pid, pgid) = recorded
            .split_once(':')
            .expect("script should record pid:pgid");
        assert_eq!(
            pid, pgid,
            "pi --version probe must run in its own process group (pid={pid}, pgid={pgid})"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn version_probe_bounds_stdout_stderr_and_kills_process_group_on_timeout() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("goat2-pi-probe-bounded-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 1. Oversized stdout (> 64 KiB) and stderr (> 64 KiB) stay capped at 64 KiB without SIGPIPE.
        let flood = dir.join("flood-pi");
        std::fs::write(
            &flood,
            "#!/bin/sh\nprintf '0.73.1\\n'\ndd if=/dev/zero bs=1024 count=200 2>/dev/null | tr '\\0' 'x'\ndd if=/dev/zero bs=1024 count=200 2>/dev/null | tr '\\0' 'y' >&2\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&flood, std::fs::Permissions::from_mode(0o755)).unwrap();
        match run_version_probe(&flood, &Default::default(), Duration::from_secs(5))
            .await
            .unwrap()
        {
            VersionProbeOutput::Completed {
                status,
                stdout,
                stderr,
            } => {
                assert!(status.success());
                assert_eq!(stdout.len(), MAX_VERSION_SCAN_BYTES);
                assert!(stderr.len() <= MAX_VERSION_SCAN_BYTES);
                assert_eq!(
                    version_from_streams(&stdout, &stderr).as_deref(),
                    Some("0.73.1")
                );
            }
            VersionProbeOutput::Missing => panic!("expected Completed"),
        }

        // 2. Hanging probe with a background descendant kills the whole process group on timeout.
        let child_pid_tmp = dir.join("child.pid.tmp");
        let child_pid_file = dir.join("child.pid");
        let hang = dir.join("hang-pi");
        std::fs::write(
            &hang,
            format!(
                "#!/bin/sh\nsleep 30 &\nprintf '%s' \"$!\" > '{}' && mv '{}' '{}'\nwait\n",
                child_pid_tmp.display(),
                child_pid_tmp.display(),
                child_pid_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&hang, std::fs::Permissions::from_mode(0o755)).unwrap();
        let err = run_version_probe(&hang, &Default::default(), Duration::from_millis(500))
            .await
            .err()
            .expect("expected timeout");
        assert!(err.to_string().contains("timed out"), "{err}");
        let pid_str = std::fs::read_to_string(&child_pid_file)
            .expect("hanging probe script must record descendant pid before timeout");
        let desc_pid = pid_str
            .trim()
            .parse::<libc::pid_t>()
            .expect("recorded descendant pid must be a valid integer");
        // SAFETY: signal 0 existence probe only.
        let alive = unsafe { libc::kill(desc_pid, 0) } == 0;
        assert!(
            !alive,
            "descendant pid {desc_pid} must be killed on probe timeout"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pi_model_capabilities_sets_reasoning_role_and_metadata() {
        let model = json!({
            "provider": "anthropic",
            "id": "claude-opus-5-5",
            "reasoning": true,
            "supportedThinkingLevels": ["off", "low", "medium", "high"],
            "contextWindow": 1_000_000,
            "maxTokens": 64_000,
            "input": ["text", "image", "pdf"],
            "serviceTiers": [{ "id": "fast", "name": "Fast" }]
        });
        let caps = model_capabilities(&model, Some("medium"));
        assert_eq!(caps.context_window_tokens, Some(1_000_000));
        assert_eq!(caps.max_output_tokens, Some(64_000));
        assert_eq!(caps.supports_reasoning, Some(true));
        assert_eq!(caps.supports_fast_mode, Some(true));
        let inputs = caps.input_modalities.as_ref().expect("input_modalities");
        assert_eq!(inputs.image, Some(true));
        assert_eq!(inputs.pdf, Some(true));
        let thinking = caps
            .option_descriptors
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|d| matches!(d, ProviderOptionDescriptor::Select { id, .. } if id == "thinking"))
            .expect("thinking descriptor");
        assert!(matches!(
            thinking,
            ProviderOptionDescriptor::Select {
                role: Some(ProviderOptionRole::Reasoning),
                ..
            }
        ));
    }
}

#[cfg(all(test, unix))]
#[path = "cli_path_tests.rs"]
mod cli_path_tests;
