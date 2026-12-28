//! Provider probe: what the host shows about Codex without a session (install, version, sign-in,
//! models). Ported from GOAT v1 (origin/dev 916b5ccc) `apps/server/src/provider/`:
//! - `CodexProvider.ts:486-620` (`probeCodexAppServerProvider`): a short-lived app-server,
//!   `initialize` (version from the user agent), `account/read`, then `model/list` (all pages; for
//!   a ChatGPT login after Codex refreshed its catalog, `requestCodexChatGptModels`) and
//!   `config/read` within the probe deadline;
//! - `CodexProvider.ts:622-668` (`probeCodexCliVersion`): `codex --version` when the app-server
//!   cannot be used;
//! - `CodexProvider.ts:730-1000` (`checkCodexProviderStatus`): status, auth and messages;
//! - `CodexProvider.ts:143-276` (`mapCodexModelCapabilities`, `parseCodexModelListResponse`),
//!   `codexModelDefaults.ts`, `CodexModelOptionDefaults.ts`, `CodexProviderAccount.ts`,
//!   `packages/shared/src/model.ts:387-393`, `packages/contracts/src/model.ts:129-134`.
//!
//! Usage limits are read via `account/rateLimits/read` during discovery for native-OpenAI ChatGPT
//! accounts and returned alongside the probe result in [ProbeOutcome].
//! Not carried: the OpenCodex route and custom models (host settings).

use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::{
    ModelCapabilities, ProviderInstanceId, ProviderOptionChoice, ProviderOptionDescriptor,
    ProviderProbeResult, ServerProviderAuth, ServerProviderAuthStatus, ServerProviderCli,
    ServerProviderModel, ServerProviderState,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::time::{Instant, timeout_at};

use crate::engine::fence::{self, Purpose};
use crate::engine::{
    CodexEngineOptions, base_launch, instance_layout, instance_options, materialize,
};
use crate::home_layout::{HomeLayout, REDACTED, Redactor};
use crate::process::{ChildProcess, Launch};
use crate::protocol::client::InitializeParams;
use crate::protocol::methods;
use crate::transport::Connection;
use goat2_engine_api::{ProbeOutcome, ProbeUsageUpdate, ProviderTarget, now_ms};

/// v1 `CODEX_AUTH_PROBE_TIMEOUT_MS`: handshake plus account and models can exceed 10 s.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
const DISCOVERY_MARGIN: Duration = Duration::from_millis(250);
const CONFIG_TIMEOUT: Duration = Duration::from_secs(3);
const CATALOG_REFRESH_TIMEOUT: Duration = Duration::from_secs(3);
const CATALOG_REFRESH_POLL: Duration = Duration::from_millis(100);
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_VERSION_STDOUT_BYTES: u64 = 64 * 1024;

pub(crate) fn parse_skills_list(
    value: &Value,
    cwd: &str,
) -> Result<Vec<goat2_contracts::ServerProviderSkill>, String> {
    let entries = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or("invalid skills/list response")?;
    let selected: Vec<&Value> = if let Some(entry) = entries
        .iter()
        .find(|entry| entry.get("cwd").and_then(Value::as_str) == Some(cwd))
    {
        vec![entry]
    } else {
        entries.iter().collect()
    };
    let mut skills = Vec::new();
    for entry in selected {
        for skill in entry
            .get("skills")
            .and_then(Value::as_array)
            .ok_or("invalid skills/list entry")?
        {
            let required = |field: &str| {
                skill
                    .get(field)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
                    .ok_or("invalid skill")
            };
            let optional = |value: Option<&Value>| {
                value
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
            };
            let interface = skill.get("interface");
            skills.push(goat2_contracts::ServerProviderSkill {
                name: required("name")?,
                path: required("path")?,
                enabled: skill
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or("invalid skill enabled")?,
                description: optional(skill.get("description")),
                scope: optional(skill.get("scope")),
                display_name: optional(interface.and_then(|v| v.get("displayName"))),
                short_description: optional(skill.get("shortDescription"))
                    .or_else(|| optional(interface.and_then(|v| v.get("shortDescription")))),
                user_invocation_only: None,
                user_invocable: None,
                ..Default::default()
            });
        }
    }
    Ok(skills)
}

/// Read workspace skills from the instance's own app-server without sending a prompt.
pub async fn probe_workspace(
    own: &CodexEngineOptions,
    target: &ProviderTarget,
    cwd: &str,
) -> Result<goat2_engine_api::WorkspaceProbeResult, goat2_engine_api::EngineError> {
    use goat2_engine_api::EngineError;
    let layout = instance_layout(own, Some(target));
    if let Some(layout) = layout.as_ref() {
        materialize(layout)
            .map_err(|_| EngineError::Unavailable("Could not prepare provider home.".into()))?;
    }
    let options = instance_options(own, target.launch.as_ref());
    let redactor = Redactor::for_layout(layout.as_ref());
    let mut launch = base_launch(
        &options,
        &options.program,
        PathBuf::from(cwd),
        layout.as_ref(),
    );
    launch.kill_grace = FORCE_KILL_AFTER;
    fence::set(&mut launch, own, Some(target), Purpose::Helper)
        .map_err(|reason| EngineError::Unavailable(redactor.diagnostic(&reason)))?;
    let mut attempts = crate::program_fallback::ProgramAttempts::new(&launch);
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let answer = loop {
        let Some(candidate) = attempts.next() else {
            unreachable!("first attempt always exists")
        };
        let mut child = match ChildProcess::start(&candidate).await {
            Ok(child) => child,
            Err(_) => {
                attempts.failed("could not start");
                if attempts.has_more() {
                    continue;
                }
                return Err(EngineError::Unavailable(format!(
                    "Could not start Codex workspace probe.{}",
                    attempts.tried_suffix()
                )));
            }
        };
        let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
            child.terminate_group().await;
            return Err(EngineError::Unavailable(
                "Codex workspace probe has no stdio.".into(),
            ));
        };
        let (conn, mut inbound) =
            Connection::start_with(stdin, stdout, None, options.transport.clone());
        let drain = tokio::spawn(async move { while inbound.recv().await.is_some() {} });
        let mut closed = false;
        let exchange = async {
            probe_initialize(&conn, &options, &mut closed)
                .await
                .map_err(|_| ())?;
            attempts.started();
            conn.notify(methods::INITIALIZED, &Value::Null)
                .map_err(|_| ())?;
            conn.request_value("skills/list", &json!({"cwds": [cwd], "forceReload": true}))
                .await
                .map_err(|_| ())
        };
        let answer = timeout_at(deadline, exchange).await;
        conn.close_input();
        child.terminate_group().await;
        drain.abort();
        if closed {
            attempts.closed(None);
            if attempts.has_more() {
                continue;
            }
            return Err(EngineError::Unavailable(format!(
                "Codex workspace discovery failed.{}",
                attempts.tried_suffix()
            )));
        }
        break answer;
    };
    let response = answer
        .map_err(|_| EngineError::Unavailable("Codex workspace discovery timed out.".into()))?
        .map_err(|_| EngineError::Unavailable("Codex workspace discovery failed.".into()))?;
    let mut skills = parse_skills_list(&response, cwd)
        .map_err(|_| EngineError::Unavailable("Codex returned invalid skills.".into()))?;
    sanitize_skill_paths(&mut skills, &redactor)?;
    Ok(goat2_engine_api::WorkspaceProbeResult {
        slash_commands: None,
        slash_commands_pending: false,
        skills: Some(skills),
        checked_at: rfc3339_now(),
    })
}

fn sanitize_skill_paths(
    skills: &mut [goat2_contracts::ServerProviderSkill],
    redactor: &Redactor,
) -> Result<(), goat2_engine_api::EngineError> {
    use goat2_engine_api::EngineError;
    for skill in skills {
        if redactor.mentions(&skill.name) {
            return Err(EngineError::Unavailable(
                "Codex returned an invalid skill name.".into(),
            ));
        }
        if redactor.mentions(&skill.path) {
            let plugin = skill.path.contains("/plugins/");
            skill.path = format!(
                "codex://skill/{}",
                url::form_urlencoded::byte_serialize(skill.name.as_bytes()).collect::<String>()
            );
            if skill.scope.is_none() || plugin {
                skill.scope = Some(if plugin { "plugin" } else { "user" }.into());
            }
        }
        skill.description = skill.description.take().map(|value| redactor.apply(&value));
        skill.scope = skill.scope.take().map(|value| redactor.apply(&value));
        skill.display_name = skill
            .display_name
            .take()
            .map(|value| redactor.apply(&value));
        skill.short_description = skill
            .short_description
            .take()
            .map(|value| redactor.apply(&value));
    }
    Ok(())
}

/// Probe the Codex this factory would start.
pub async fn probe(options: &CodexEngineOptions) -> ProviderProbeResult {
    probe_with(options, PROBE_TIMEOUT).await
}

/// v1 CODEX_APP_SERVER_PROBE_FORCE_KILL_AFTER.
const FORCE_KILL_AFTER: Duration = Duration::from_secs(2);

/// [probe] with an explicit budget (tests).
pub async fn probe_with(options: &CodexEngineOptions, budget: Duration) -> ProviderProbeResult {
    let outcome = probe_layout_full(
        options,
        None,
        None,
        LoginHint::Home(codex_home_setting(options)),
        budget,
        &Redactor::default(),
        &mut None,
    )
    .await;
    without_credentials(outcome.probe)
}

/// What the sign-in message names (v1 `accountProbeStatus` names the CODEX_HOME setting).
enum LoginHint {
    /// The shared home settings name, if any (v1 `homePath`).
    Home(Option<String>),
    /// An instance with its own private home: `codex login` in any other home would sign in
    /// another account, and its path is never shown, so the message points at signing in this
    /// instance.
    Instance,
}

/// [probe] for one provider instance: its launch settings and its own Codex home, laid out first
/// (v1 materializes it before probing, CodexDriver.ts:310). The sign-in hint names the shared
/// home from settings (v1 `homePath`, CodexProvider.ts:789), never the private one.
pub async fn probe_instance(
    options: &CodexEngineOptions,
    target: &ProviderTarget,
) -> ProviderProbeResult {
    probe_instance_with(options, target, PROBE_TIMEOUT).await
}

/// [probe_instance] with an explicit budget (tests).
pub async fn probe_instance_with(
    options: &CodexEngineOptions,
    target: &ProviderTarget,
    budget: Duration,
) -> ProviderProbeResult {
    probe_instance_full_with(options, target, budget)
        .await
        .probe
}

/// [probe_instance] returning both the probe status and any usage-limits update.
pub async fn probe_instance_full(
    options: &CodexEngineOptions,
    target: &ProviderTarget,
) -> ProbeOutcome {
    probe_instance_full_with(options, target, PROBE_TIMEOUT).await
}

/// [probe_instance_full] with an explicit budget (tests).
pub async fn probe_instance_full_with(
    options: &CodexEngineOptions,
    target: &ProviderTarget,
    budget: Duration,
) -> ProbeOutcome {
    probe_instance_full_route_with(options, target, budget)
        .await
        .0
}

/// [probe_instance_full] plus the model endpoint the instance routes through when that leaves
/// OpenAI (v1 `effectiveBaseUrl` with a non-OpenAI route; a local model proxy), else None.
pub async fn probe_instance_full_route(
    options: &CodexEngineOptions,
    target: &ProviderTarget,
) -> (ProbeOutcome, Option<String>) {
    probe_instance_full_route_with(options, target, PROBE_TIMEOUT).await
}

/// [probe_instance_full_route] with an explicit budget (tests).
pub async fn probe_instance_full_route_with(
    own: &CodexEngineOptions,
    target: &ProviderTarget,
    budget: Duration,
) -> (ProbeOutcome, Option<String>) {
    let mut route = None;
    // The shared home comes from the factory's own settings: an instance's environment
    // cannot move it.
    let layout = instance_layout(own, Some(target));
    let options = instance_options(own, target.launch.as_ref());
    let hint = match &layout {
        Some(HomeLayout::AuthOverlay { .. }) => LoginHint::Instance,
        Some(HomeLayout::Direct { .. }) => {
            LoginHint::Home(target.shared_home.as_ref().map(|p| p.display().to_string()))
        }
        None => LoginHint::Home(codex_home_setting(&options)),
    };
    let laid_out = layout.as_ref().map(materialize).transpose();
    // After the layout, so the home exists and its canonical spelling is known too.
    let redact = Redactor::for_layout(layout.as_ref());
    let mut outcome = match laid_out {
        Err(message) => {
            let binary_path = resolve_binary(&options.program, &options);
            ProbeOutcome {
                probe: failed(
                    rfc3339_now(),
                    binary_path.is_some(),
                    None,
                    None,
                    binary_path,
                    message,
                ),
                usage: ProbeUsageUpdate::Unchanged,
            }
        }
        Ok(_) => {
            probe_layout_full(
                &options,
                Some((own, target)),
                layout.as_ref(),
                hint,
                budget,
                &redact,
                &mut route,
            )
            .await
        }
    };
    outcome.probe = without_credentials(without_private_home(outcome.probe, &redact));
    (outcome, route)
}

/// The probe message can carry Codex's stderr or an RPC message: credential-shaped tokens are
/// removed (the shared ruleset's diagnostic profile, goat2-secret-redaction).
fn without_credentials(mut result: ProviderProbeResult) -> ProviderProbeResult {
    result.message = result
        .message
        .map(|m| goat2_secret_redaction::redact_diagnostic(&m));
    result
}

/// Owner decision: credentials Codex refused on a turn show on the provider. An API key is
/// "Key rejected" (enter a new key); a ChatGPT sign-in is "Sign-in rejected" (sign in again);
/// an unknown credential (a route away from OpenAI) is "Credentials rejected". A probe that
/// already reports an error keeps its own, more direct diagnosis.
pub(crate) fn mark_rejected(result: &mut ProviderProbeResult) {
    if result.status == ServerProviderState::Error
        || (result.auth.status != ServerProviderAuthStatus::Authenticated
            && result.auth.status != ServerProviderAuthStatus::Unknown)
    {
        return;
    }
    let (label, message) = match result.auth.auth_type.as_deref() {
        Some("apiKey") => (
            "Key rejected",
            "Codex rejected this API key. Enter a new key.",
        ),
        Some("chatgpt") => (
            "Sign-in rejected",
            "Codex rejected this sign-in. Sign in again.",
        ),
        _ => (
            "Credentials rejected",
            "Codex's credentials for this provider were rejected. Enter a new key or sign in again.",
        ),
    };
    result.status = ServerProviderState::Error;
    result.auth.status = ServerProviderAuthStatus::Unauthenticated;
    result.auth.label = Some(label.into());
    result.message = Some(message.into());
}

/// A probe result with no trace of the instance's private home (never shown): every text,
/// including the catalog's names and option labels, is redacted. A model whose id names the
/// home cannot be redacted (the id is what a turn sends back to Codex), so it is left out and
/// the result says so.
fn without_private_home(mut result: ProviderProbeResult, redact: &Redactor) -> ProviderProbeResult {
    let before = result.models.len();
    result
        .models
        .retain(|m| !redact.mentions(&m.slug) && !m.slug.contains(REDACTED));
    let left_out = before - result.models.len();
    let mut result = redact.value(result);
    if left_out > 0 {
        if result.status == ServerProviderState::Ready {
            result.status = ServerProviderState::Warning;
        }
        let note = format!(
            "{left_out} Codex model(s) named this instance's private home and are not listed."
        );
        result.message = Some(match result.message.take() {
            Some(message) => format!("{message} {note}"),
            None => note,
        });
    }
    result
}

async fn probe_layout_full(
    options: &CodexEngineOptions,
    whose: Option<(&CodexEngineOptions, &ProviderTarget)>,
    layout: Option<&HomeLayout>,
    login_hint: LoginHint,
    budget: Duration,
    redact: &Redactor,
    route: &mut Option<String>,
) -> ProbeOutcome {
    let checked_at = rfc3339_now();
    let program = options.program.clone();
    let mut binary_path = resolve_binary(&program, options);
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir());
    let volume_key = whose.map_or("codex", |(_, target)| target.instance_id.as_str());
    if let Some(issue) = crate::state_volume::preflight_codex_state_volume(options, layout).await {
        crate::state_volume::record_volume_issue(volume_key, &issue);
        return ProbeOutcome {
            probe: failure_after_version(
                options,
                &program,
                &cwd,
                checked_at,
                binary_path,
                issue.message,
            )
            .await,
            usage: ProbeUsageUpdate::Unchanged,
        };
    }
    let deadline = Instant::now() + budget;
    let spawned_at_ms = now_ms();
    let mut launch = base_launch(options, &program, cwd.clone(), layout);
    launch.kill_grace = FORCE_KILL_AFTER;
    let (own, target) = whose.map_or((options, None), |(own, target)| (own, Some(target)));
    if let Err(reason) = fence::set(&mut launch, own, target, Purpose::Helper) {
        let version =
            failure_after_version(options, &program, &cwd, checked_at, binary_path, reason);
        return ProbeOutcome {
            probe: version.await,
            usage: ProbeUsageUpdate::Unchanged,
        };
    }
    let mut attempts = crate::program_fallback::ProgramAttempts::new(&launch);
    let (outcome, stderr_brief) = loop {
        let Some(candidate) = attempts.next() else {
            unreachable!("first attempt always exists")
        };
        let mut child = match ChildProcess::start(&candidate).await {
            Err(_) if attempts.has_more() => {
                attempts.failed("could not start");
                continue;
            }
            Ok(child) => child,
            Err(error) if command_missing(&error, binary_path.as_deref(), &cwd) => {
                return ProbeOutcome {
                    probe: failed(
                        checked_at,
                        false,
                        Some(ServerProviderCli::Missing),
                        None,
                        binary_path,
                        could_not_start(&program),
                    ),
                    usage: ProbeUsageUpdate::Unchanged,
                };
            }
            Err(error) => {
                attempts.failed("could not start");
                return ProbeOutcome {
                    probe: failure_after_version(
                        options,
                        &program,
                        &cwd,
                        checked_at,
                        binary_path,
                        format!(
                            "Codex app-server provider probe failed: {error}.{}",
                            attempts.tried_suffix()
                        ),
                    )
                    .await,
                    usage: ProbeUsageUpdate::Unchanged,
                };
            }
        };
        let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
            child.kill_group();
            return ProbeOutcome {
                probe: failure_after_version(
                    options,
                    &program,
                    &cwd,
                    checked_at,
                    binary_path,
                    "Codex app-server provider probe failed: no stdio.".into(),
                )
                .await,
                usage: ProbeUsageUpdate::Unchanged,
            };
        };
        let (conn, mut inbound) =
            Connection::start_with(stdin, stdout, None, options.transport.clone());
        // Notifications during the probe carry nothing the probe reports.
        let drain = tokio::spawn(async move { while inbound.recv().await.is_some() {} });
        let mut closed = false;
        let outcome = timeout_at(deadline, async {
            let initialized = probe_initialize(&conn, options, &mut closed).await?;
            if let Some(path) = attempts.started() {
                binary_path = Some(path.display().to_string());
            }
            discover(
                &conn,
                initialized,
                options,
                &cwd,
                spawned_at_ms,
                deadline - DISCOVERY_MARGIN,
                redact,
            )
            .await
        })
        .await;
        conn.close_input();
        child.terminate_group().await;
        drain.abort();
        let stderr_brief = crate::state_volume::brief_stderr_cause(redact, &child.stderr_tail());
        if closed {
            attempts.closed(stderr_brief.as_ref().map(|(cause, _)| cause.as_str()));
            if !matches!(stderr_brief, Some((_, Some(_)))) && attempts.has_more() {
                continue;
            }
        }
        break (outcome, stderr_brief);
    };
    match outcome {
        Err(_) => {
            if let Some((_, Some(issue))) = &stderr_brief {
                crate::state_volume::record_volume_issue(volume_key, issue);
            }
            let message = match stderr_brief {
                Some((cause, _)) => {
                    format!("Timed out while checking Codex app-server provider status: {cause}")
                }
                None => "Timed out while checking Codex app-server provider status.".into(),
            };
            ProbeOutcome {
                probe: failed(
                    checked_at,
                    true,
                    None,
                    None,
                    binary_path,
                    format!("{message}{}", attempts.tried_suffix()),
                ),
                usage: ProbeUsageUpdate::Unchanged,
            }
        }
        Ok(Err(error)) => {
            let message = match stderr_brief {
                Some((_, Some(issue))) => {
                    crate::state_volume::record_volume_issue(volume_key, &issue);
                    issue.message
                }
                Some((cause, None)) => {
                    format!("Codex app-server provider probe failed: {error}: {cause}.")
                }
                None => format!("Codex app-server provider probe failed: {error}."),
            };
            let message = format!("{message}{}", attempts.tried_suffix());
            ProbeOutcome {
                probe: failure_after_version(
                    options,
                    &program,
                    &cwd,
                    checked_at,
                    binary_path,
                    message,
                )
                .await,
                usage: ProbeUsageUpdate::Unchanged,
            }
        }
        Ok(Ok(mut snapshot)) => {
            crate::state_volume::clear_volume_issue(volume_key);
            if routes_away_from_openai(snapshot.effective_base_url.as_deref()) {
                route.clone_from(&snapshot.effective_base_url);
            }
            let usage = usage_from_snapshot(
                whose.map(|(_, target)| &target.instance_id),
                &mut snapshot,
                &checked_at,
            );
            let probe = from_snapshot(
                snapshot,
                login_hint,
                checked_at,
                binary_path,
                has_env_openai_api_key(options),
            );
            ProbeOutcome { probe, usage }
        }
    }
}

fn usage_from_snapshot(
    instance_id: Option<&ProviderInstanceId>,
    snapshot: &mut Snapshot,
    checked_at: &str,
) -> ProbeUsageUpdate {
    let Some(instance_id) = instance_id else {
        return ProbeUsageUpdate::Unchanged;
    };
    let effective = snapshot.effective_base_url.as_deref();
    if snapshot.non_openai_route
        || routes_away_from_openai(effective)
        || snapshot
            .config
            .as_ref()
            .is_some_and(|c| !routes_to_native_openai(c))
    {
        return ProbeUsageUpdate::Unchanged;
    }
    if snapshot.account.account_type() == Some("chatgpt") {
        // v1 codexRoutesSpendNativeQuota (CodexProviderAccount.ts:119-123): only record native
        // quota when OpenAI auth is required and config was read cleanly.
        if !snapshot.account.requires_openai_auth || snapshot.config.is_none() {
            return ProbeUsageUpdate::Unchanged;
        }
        match snapshot.rate_limits.take() {
            Some(Ok((read, read_at_ms))) => {
                if !crate::usage::read_has_main_limit(&read) {
                    ProbeUsageUpdate::Unchanged
                } else {
                    ProbeUsageUpdate::Snapshot(crate::usage::snapshot_from_read(
                        instance_id,
                        read,
                        read_at_ms,
                    ))
                }
            }
            Some(Err(RateLimitsReadError::TimedOut)) => {
                ProbeUsageUpdate::Snapshot(crate::usage::unavailable_snapshot(
                    instance_id,
                    checked_at.to_string(),
                    Some("Codex rate-limits request timed out".to_owned()),
                ))
            }
            Some(Err(RateLimitsReadError::Failed)) | None => {
                ProbeUsageUpdate::Snapshot(crate::usage::unavailable_snapshot(
                    instance_id,
                    checked_at.to_string(),
                    Some("Codex rate-limits request failed".to_owned()),
                ))
            }
        }
    } else if snapshot.account.account_type().is_some()
        || (snapshot.account.account.is_none() && snapshot.account.requires_openai_auth)
    {
        ProbeUsageUpdate::Clear
    } else {
        ProbeUsageUpdate::Unchanged
    }
}

/// v1 classifySpawnFailure "missing": not found is also what a vanished cwd or a missing
/// interpreter gives; only a command that cannot be found counts (CodexProvider.ts:655-665).
fn command_missing(error: &std::io::Error, binary_path: Option<&str>, cwd: &Path) -> bool {
    error.kind() == std::io::ErrorKind::NotFound && binary_path.is_none() && cwd.is_dir()
}

mod account;
mod model_selection;
mod models;
mod version;
mod wire;
pub(crate) use account::{UsageRoute, session_usage_route};
use account::{
    account_status, auth, codex_endpoint, codex_home_setting, has_env_openai_api_key,
    read_effective_base_url, routes_away_from_openai, routes_to_native_openai,
};
#[cfg(test)]
use account::{custom_endpoint, hostname, origin, parse_url};
use model_selection::{apply_dynamic_legacy, codex_commands, preferred_default};
pub(crate) use models::{
    CODEX_AUDIO_MIME_TYPES, CODEX_MAX_AUDIO_ATTACHMENT_BYTES, CODEX_MAX_INLINE_AUDIO_URL_BYTES,
    model_turn_capabilities, supports_audio_input,
};
use models::{chatgpt_models, configured_cyber_access, configured_service_tier, deadline_models};
pub use models::{format_model_name, model_from_codex};
pub(crate) use version::cli_version;
pub use version::version_from_cli_output;
use version::{could_not_start, failed, failure_after_version};
pub(crate) use version::{resolve_binary, version_from_user_agent};
use wire::{
    AccountResponse, AccountResponseShape, InitializeResponse, Obj, RateLimitsReadError, Snapshot,
    decodes_as, read_config,
};

// Only a transport loss before the initialize answer can trigger another start.
// A refusal or a later catalog error belongs to the responding server.
async fn probe_initialize(
    conn: &Connection,
    options: &CodexEngineOptions,
    closed: &mut bool,
) -> Result<Value, String> {
    conn.request_value(
        methods::INITIALIZE,
        &InitializeParams::goat(&options.client_version),
    )
    .await
    .map_err(|error| {
        *closed = matches!(error, crate::transport::CallError::Closed);
        error.to_string()
    })
}

async fn discover(
    conn: &Connection,
    initialized: Value,
    options: &CodexEngineOptions,
    cwd: &Path,
    spawned_at_ms: i64,
    discovery_deadline: Instant,
    redact: &Redactor,
) -> Result<Snapshot, String> {
    let Obj(init): Obj<InitializeResponse> = serde_json::from_value(initialized)
        .map_err(|e| format!("initialize answered an unreadable response: {e}"))?;
    conn.notify(methods::INITIALIZED, &Value::Null)
        .map_err(|e| e.to_string())?;
    let version = version_from_user_agent(&init.user_agent);
    // v1 withCodexAppServerClient (CodexProvider.ts:453-461): the effective endpoint from the
    // config Codex reads for this cwd.
    let route_config = conn
        .request_value(
            methods::CONFIG_READ,
            &json!({ "cwd": cwd, "includeLayers": false }),
        )
        .await
        .ok()
        .and_then(read_config);
    let effective_base_url = route_config
        .as_ref()
        .and_then(|c| read_effective_base_url(c, openai_base_url_env(options).as_deref()));
    let non_openai_route = routes_away_from_openai(effective_base_url.as_deref())
        || route_config
            .as_ref()
            .is_some_and(|c| !routes_to_native_openai(c));
    let account_value = conn
        .request_value("account/read", &json!({}))
        .await
        .map_err(|e| format!("account/read: {e}"))?;
    decodes_as::<AccountResponseShape>(&account_value)
        .map_err(|e| format!("account/read answered an unreadable account: {e}"))?;
    let account: AccountResponse = serde_json::from_value(account_value)
        .map_err(|e| format!("account/read answered an unreadable account: {e}"))?;
    if account.account.is_none()
        && account.requires_openai_auth
        && !routes_away_from_openai(effective_base_url.as_deref())
    {
        let (skills, skills_failed) = machine_skills(conn, cwd, discovery_deadline, redact).await;
        return Ok(Snapshot {
            version,
            account,
            effective_base_url,
            non_openai_route,
            models: Some(Vec::new()),
            hidden_models: std::collections::HashSet::new(),
            skills,
            skills_failed,
            config: None,
            rate_limits: None,
        });
    }
    // v1 runs these together under the discovery deadline (CodexProvider.ts:535-600); the
    // config read has its own 3 s cap and gates account/rateLimits/read on a readable native
    // OpenAI config with OpenAI auth required (v1 codexRoutesSpendNativeQuota).
    let config_and_rate_limits = async {
        let config = timeout_at(
            discovery_deadline.min(Instant::now() + CONFIG_TIMEOUT),
            conn.request_value(methods::CONFIG_READ, &json!({ "includeLayers": false })),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(read_config);
        let native_quota = account.account_type() == Some("chatgpt")
            && account.requires_openai_auth
            && !non_openai_route
            && config.as_ref().is_some_and(routes_to_native_openai);
        let rate_limits = if native_quota {
            match timeout_at(
                discovery_deadline,
                conn.request::<_, crate::usage::RateLimitsRead>(
                    methods::ACCOUNT_RATE_LIMITS_READ,
                    &Value::Null,
                ),
            )
            .await
            {
                Ok(Ok(read)) => Some(Ok((read, now_ms()))),
                Ok(Err(_)) => Some(Err(RateLimitsReadError::Failed)),
                Err(_) => Some(Err(RateLimitsReadError::TimedOut)),
            }
        } else {
            None
        };
        (config, rate_limits)
    };
    let model_list = async {
        if account.account_type() == Some("chatgpt") {
            chatgpt_models(
                conn,
                Some(init.codex_home.as_str()),
                spawned_at_ms,
                discovery_deadline,
                redact,
            )
            .await
        } else {
            deadline_models(conn, discovery_deadline, redact).await
        }
    };
    let ((config, rate_limits), models, (skills, skills_failed)) = tokio::join!(
        config_and_rate_limits,
        model_list,
        machine_skills(conn, cwd, discovery_deadline, redact),
    );
    let (models, hidden_models) = match models? {
        Some(listed) => (Some(listed.models), listed.hidden_slugs),
        None => (None, std::collections::HashSet::new()),
    };
    Ok(Snapshot {
        version,
        account,
        effective_base_url,
        non_openai_route,
        models,
        hidden_models,
        skills,
        skills_failed,
        config,
        rate_limits,
    })
}

async fn machine_skills(
    conn: &Connection,
    cwd: &Path,
    deadline: Instant,
    redact: &Redactor,
) -> (Option<Vec<goat2_contracts::ServerProviderSkill>>, bool) {
    let result = timeout_at(
        deadline,
        conn.request_value("skills/list", &json!({"cwds": [cwd], "forceReload": true})),
    )
    .await;
    let skills = match result {
        Ok(Ok(value)) => parse_skills_list(&value, &cwd.to_string_lossy()).ok(),
        _ => None,
    };
    match skills {
        Some(mut skills) => {
            if sanitize_skill_paths(&mut skills, redact).is_ok() {
                (Some(skills), false)
            } else {
                (None, true)
            }
        }
        _ => (None, true),
    }
}

/// The factory's OPENAI_BASE_URL for Codex, else the host's (Codex inherits it).
fn openai_base_url_env(options: &CodexEngineOptions) -> Option<String> {
    options
        .env_set
        .iter()
        .rev()
        .find(|(k, _)| k == "OPENAI_BASE_URL")
        .map(|(_, v)| v.to_string_lossy().into_owned())
        .or_else(|| std::env::var("OPENAI_BASE_URL").ok())
}

fn from_snapshot(
    snapshot: Snapshot,
    login_hint: LoginHint,
    checked_at: String,
    binary_path: Option<String>,
    env_api_key: bool,
) -> ProviderProbeResult {
    let effective = snapshot.effective_base_url.as_deref();
    let (status, mut auth, message) =
        account_status(&snapshot.account, effective, login_hint, env_api_key);
    let config = snapshot.config.as_ref();
    auth.endpoint = codex_endpoint(config, effective);
    let models = snapshot.models.as_ref().map(|models| {
        let models = preferred_default(models.clone(), &snapshot.hidden_models);
        let models = apply_dynamic_legacy(models, &snapshot.hidden_models);
        let models = configured_service_tier(
            models,
            config
                .and_then(|c| c.get("service_tier"))
                .and_then(Value::as_str),
        );
        configured_cyber_access(models, &snapshot.account, config)
    });
    let (mut status, mut message) = match (&models, message) {
        (_, Some(message)) => (status, Some(message)),
        (None, None) => (
            ServerProviderState::Warning,
            Some("Codex did not return its model catalog in time.".to_string()),
        ),
        (Some(_), None) => (status, None),
    };
    if snapshot.skills_failed {
        if status == ServerProviderState::Ready {
            status = ServerProviderState::Warning;
        }
        let note = "Could not discover Codex skills.";
        message = Some(
            message
                .map(|old| format!("{old} {note}"))
                .unwrap_or_else(|| note.to_owned()),
        );
    }
    ProviderProbeResult {
        // Advertise only commands that have native execution paths in GOAT 2.
        slash_commands: Some(codex_commands(false)),
        skills: snapshot.skills,
        installed: true,
        version: snapshot.version,
        installed_version: None,
        cli: Some(ServerProviderCli::Present),
        binary_path,
        status,
        auth,
        provider_sources: None,
        models: models.clone().unwrap_or_default(),
        catalog_freshness: models
            .as_ref()
            .filter(|m| !m.is_empty())
            .map(|_| goat2_contracts::CatalogFreshness::Live),
        catalog_fetched_at: models
            .as_ref()
            .filter(|m| !m.is_empty())
            .map(|_| checked_at.clone()),
        checked_at,
        message,
    }
}

/// RFC 3339 UTC with milliseconds, as v1 `DateTime.formatIso`.
pub use goat2_engine_api::now_rfc3339 as rfc3339_now;
pub use goat2_engine_api::parse_rfc3339_ms;
pub use goat2_engine_api::rfc3339_ms as format_rfc3339_ms;

#[cfg(test)]
mod tests;
