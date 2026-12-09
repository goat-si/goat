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

/// v1 `PREFERRED_DEFAULT_CODEX_MODELS`: the first present in model/list is the default.
const PREFERRED_DEFAULT_MODELS: [&str; 3] = ["gpt-6-astra", "gpt-5.6-sol", "gpt-5.6-terra"];

fn parse_skills_list(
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
            });
        }
    }
    Ok(skills)
}

/// Read workspace skills from the instance's own app-server without sending a prompt.
pub async fn probe_workspace(
    options: &CodexEngineOptions,
    target: &ProviderTarget,
    cwd: &str,
) -> Result<goat2_engine_api::WorkspaceProbeResult, goat2_engine_api::EngineError> {
    use goat2_engine_api::EngineError;
    let layout = instance_layout(options, Some(target));
    if let Some(layout) = layout.as_ref() {
        materialize(layout)
            .map_err(|_| EngineError::Unavailable("Could not prepare provider home.".into()))?;
    }
    let options = instance_options(options, target.launch.as_ref());
    let redactor = Redactor::for_layout(layout.as_ref());
    let mut launch = base_launch(
        &options,
        &options.program,
        PathBuf::from(cwd),
        layout.as_ref(),
    );
    launch.kill_grace = FORCE_KILL_AFTER;
    let mut child = ChildProcess::spawn(&launch)
        .map_err(|_| EngineError::Unavailable("Could not start Codex workspace probe.".into()))?;
    let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
        child.terminate_group().await;
        return Err(EngineError::Unavailable(
            "Codex workspace probe has no stdio.".into(),
        ));
    };
    let (conn, mut inbound) =
        Connection::start_with(stdin, stdout, None, options.transport.clone());
    let drain = tokio::spawn(async move { while inbound.recv().await.is_some() {} });
    let exchange = async {
        let _: Value = conn
            .request_value(
                methods::INITIALIZE,
                &InitializeParams::goat(&options.client_version),
            )
            .await
            .map_err(|_| ())?;
        conn.notify(methods::INITIALIZED, &Value::Null)
            .map_err(|_| ())?;
        conn.request_value("skills/list", &json!({"cwds": [cwd], "forceReload": true}))
            .await
            .map_err(|_| ())
    };
    let answer = tokio::time::timeout(PROBE_TIMEOUT, exchange).await;
    conn.close_input();
    child.terminate_group().await;
    drain.abort();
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

fn codex_commands(_managed: bool) -> Vec<goat2_contracts::ServerProviderSlashCommand> {
    use goat2_contracts::ServerProviderSlashCommand as Command;
    // Feedback still requires native dispatch.
    vec![
        Command {
            name: "compact".into(),
            description: Some("Summarize the conversation and reduce context usage".into()),
            input: None,
        },
        Command {
            name: "goal".into(),
            description: Some("Set a goal Codex keeps working toward until it is done".into()),
            input: Some(goat2_contracts::ServerProviderSlashCommandInput {
                hint: "Objective, or pause, resume, clear".into(),
            }),
        },
    ]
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
    options: &CodexEngineOptions,
    target: &ProviderTarget,
    budget: Duration,
) -> (ProbeOutcome, Option<String>) {
    let mut route = None;
    // The shared home comes from the factory's own settings: an instance's environment
    // cannot move it.
    let layout = instance_layout(options, Some(target));
    let options = instance_options(options, target.launch.as_ref());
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
                Some(&target.instance_id),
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
    instance_id: Option<&ProviderInstanceId>,
    layout: Option<&HomeLayout>,
    login_hint: LoginHint,
    budget: Duration,
    redact: &Redactor,
    route: &mut Option<String>,
) -> ProbeOutcome {
    let checked_at = rfc3339_now();
    let program = options.program.clone();
    let binary_path = resolve_binary(&program, options);
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir());
    let deadline = Instant::now() + budget;
    let spawned_at_ms = now_ms();
    let mut launch = base_launch(options, &program, cwd.clone(), layout);
    launch.kill_grace = FORCE_KILL_AFTER;
    let mut child = match ChildProcess::spawn(&launch) {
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
            return ProbeOutcome {
                probe: failure_after_version(
                    options,
                    &program,
                    &cwd,
                    checked_at,
                    binary_path,
                    format!("Codex app-server provider probe failed: {error}."),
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
    let outcome = timeout_at(
        deadline,
        discover(
            &conn,
            options,
            &cwd,
            spawned_at_ms,
            deadline - DISCOVERY_MARGIN,
            redact,
        ),
    )
    .await;
    conn.close_input();
    child.terminate_group().await;
    drain.abort();
    match outcome {
        Err(_) => ProbeOutcome {
            probe: failed(
                checked_at,
                true,
                None,
                None,
                binary_path,
                "Timed out while checking Codex app-server provider status.".into(),
            ),
            usage: ProbeUsageUpdate::Unchanged,
        },
        Ok(Err(error)) => ProbeOutcome {
            probe: failure_after_version(
                options,
                &program,
                &cwd,
                checked_at,
                binary_path,
                format!("Codex app-server provider probe failed: {error}."),
            )
            .await,
            usage: ProbeUsageUpdate::Unchanged,
        },
        Ok(Ok(mut snapshot)) => {
            if routes_away_from_openai(snapshot.effective_base_url.as_deref()) {
                route.clone_from(&snapshot.effective_base_url);
            }
            let usage = usage_from_snapshot(instance_id, &mut snapshot, &checked_at);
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

enum RateLimitsReadError {
    TimedOut,
    Failed,
}

/// v1 `CodexAppServerProviderSnapshot`, the parts GOAT 2 reports.
struct Snapshot {
    version: Option<String>,
    account: AccountResponse,
    /// v1 `effectiveBaseUrl`: the endpoint the config Codex read for the cwd selects.
    effective_base_url: Option<String>,
    /// Whether the cwd route config already selects a non-OpenAI endpoint/provider.
    non_openai_route: bool,
    /// None when the catalog did not arrive within the discovery deadline.
    models: Option<Vec<ServerProviderModel>>,
    skills: Option<Vec<goat2_contracts::ServerProviderSkill>>,
    skills_failed: bool,
    /// `config/read` `config` (no cwd); None when unread.
    config: Option<Value>,
    /// `account/rateLimits/read` answer and answer timestamp (ms) for native-OpenAI ChatGPT
    /// accounts; `None` when unread.
    rate_limits: Option<Result<(crate::usage::RateLimitsRead, i64), RateLimitsReadError>>,
}

/// A JSON object decoded as `T`. serde lets a JSON array fill a struct by position (and an
/// internally tagged enum with its tag first); the pinned schema and v1's `Schema.Struct` accept
/// only objects, so every struct the probe checks is read through this.
struct Obj<T>(T);

impl<'de, T: serde::de::DeserializeOwned> Deserialize<'de> for Obj<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        if !value.is_object() {
            return Err(serde::de::Error::custom("expected an object"));
        }
        serde_json::from_value(value)
            .map(Obj)
            .map_err(serde::de::Error::custom)
    }
}

/// Whether `value` is an object that decodes as `T` (see `Obj`).
fn decodes_as<T: serde::de::DeserializeOwned>(value: &Value) -> Result<(), serde_json::Error> {
    serde_json::from_value::<Obj<T>>(value.clone()).map(|_| ())
}

/// The pinned `InitializeResponse` (schema/codex-0.167.0/v1/InitializeResponse.json): v1 decodes every
/// client response with Codex's schema (packages/effect-codex-app-server/src/client.ts:276-288),
/// so a missing required field fails the probe.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct InitializeResponse {
    user_agent: String,
    codex_home: String,
    platform_family: String,
    platform_os: String,
}

/// `account/read` as the probe reads it, after `AccountResponseShape` accepted the answer.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountResponse {
    #[serde(default)]
    account: Option<Value>,
    requires_openai_auth: bool,
}

/// `account/read` checked by the pinned `GetAccountResponse` (schema/codex-0.167.0/v2/
/// GetAccountResponse.json) for what the probe reads, as v1 decodes it (packages/effect-codex-app-server/
/// src/client.ts:276-288): `requiresOpenaiAuth` required, `account` null or one of the tagged variants,
/// a ChatGPT account with `email` present (may be null) and a string `planType`. Written difference
/// (owner decision): any `planType` string and unchecked workspace fields, as v1's older decoder; the
/// 0.167.0 `gcp` account, which v1's decoder predates, is accepted. Unknown fields are tolerated.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct AccountResponseShape {
    account: Option<Obj<AccountShape>>,
    requires_openai_auth: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
#[allow(dead_code)]
enum AccountShape {
    ApiKey {},
    #[serde(rename_all = "camelCase")]
    Chatgpt {
        /// Required, may be null.
        #[serde(deserialize_with = "present_nullable")]
        email: Option<String>,
        plan_type: String,
    },
    #[serde(rename_all = "camelCase")]
    AmazonBedrock {
        #[serde(default)]
        uses_codex_managed_credentials: bool,
    },
    Gcp {},
}

/// A required field whose value may be `null` (absent is an error, unlike a plain `Option`).
fn present_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// `config/read` checked by the pinned `ConfigReadResponse` (schema/codex-0.167.0/v2/
/// ConfigReadResponse.json) for its required fields (`config` object, `origins` with each layer's `name`
/// and `version`) and the typed config fields the probe reads (`model_provider`, `service_tier`). An
/// answer that fails counts as an unread config, as v1's failed decode does. Written difference
/// (owner decision): config fields the probe never reads are not type-checked, so a mistyped
/// unrelated field cannot change the sign-in state. `openai_base_url`, `model_providers` and `features`
/// are not in the pinned schema; v1 reads them leniently and so does the route code.
#[derive(Deserialize)]
#[allow(dead_code)]
struct ConfigReadShape {
    config: Obj<ConfigShape>,
    origins: std::collections::HashMap<String, Obj<ConfigLayerMetadataShape>>,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct ConfigShape {
    model_provider: Option<String>,
    service_tier: Option<String>,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct ConfigLayerMetadataShape {
    name: Obj<ConfigLayerSourceShape>,
    version: String,
}

/// The pinned `ConfigLayerSource` variants and their required fields.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
#[allow(dead_code)]
enum ConfigLayerSourceShape {
    PackagedDefaults {
        file: String,
    },
    Mdm {
        domain: String,
        key: String,
    },
    System {
        file: String,
    },
    EnterpriseManaged {
        id: String,
        name: String,
    },
    User {
        file: String,
        #[serde(default)]
        profile: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Project {
        dot_codex_folder: String,
    },
    SessionFlags {},
    LegacyManagedConfigTomlFromFile {
        file: String,
    },
    LegacyManagedConfigTomlFromMdm {},
}

/// The `config` of a `config/read` answer that matches `ConfigReadShape`; `None` otherwise.
fn read_config(answer: Value) -> Option<Value> {
    if !answer.get("config").is_some_and(Value::is_object)
        || !answer.get("origins").is_some_and(Value::is_object)
    {
        return None;
    }
    decodes_as::<ConfigReadShape>(&answer).ok()?;
    answer.get("config").cloned()
}

impl AccountResponse {
    fn account_type(&self) -> Option<&str> {
        self.account.as_ref()?.get("type")?.as_str()
    }
}

async fn discover(
    conn: &Connection,
    options: &CodexEngineOptions,
    cwd: &Path,
    spawned_at_ms: i64,
    discovery_deadline: Instant,
    redact: &Redactor,
) -> Result<Snapshot, String> {
    let Obj(init): Obj<InitializeResponse> = serde_json::from_value(
        conn.request_value(
            methods::INITIALIZE,
            &InitializeParams::goat(&options.client_version),
        )
        .await
        .map_err(|e| e.to_string())?,
    )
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
    Ok(Snapshot {
        version,
        account,
        effective_base_url,
        non_openai_route,
        models: models?,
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

/// The catalog within the deadline: `None` when it passed; an error when Codex refused or
/// answered unreadably (v1 propagates it to the failure path; only the deadline makes the
/// catalog absent).
async fn deadline_models(
    conn: &Connection,
    deadline: Instant,
    redact: &Redactor,
) -> Result<Option<Vec<ServerProviderModel>>, String> {
    match timeout_at(deadline, all_models(conn, redact)).await {
        Ok(result) => result.map(Some),
        Err(_) => Ok(None),
    }
}

/// v1 `requestAllCodexModels`: every page of model/list.
/// The pinned codex 0.167.0 `Model` definition (schema/codex-0.167.0/v2/ModelListResponse.json): v1
/// decodes every client response with Codex's schema (packages/effect-codex-app-server/src/
/// client.ts:276-288), so one entry that does not match (a missing or mistyped field, an unknown
/// enum value, an empty reasoning effort) fails the whole catalog instead of thinning it. Unknown
/// fields are tolerated, as there.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct ModelShape {
    id: String,
    model: String,
    display_name: String,
    description: String,
    hidden: bool,
    is_default: bool,
    default_reasoning_effort: ReasoningEffort,
    supported_reasoning_efforts: Vec<Obj<ReasoningEffortOptionShape>>,
    #[serde(default)]
    additional_speed_tiers: Vec<String>,
    availability_nux: Option<Obj<AvailabilityNuxShape>>,
    available_access_programs: Option<Obj<AccessProgramsShape>>,
    default_service_tier: Option<String>,
    #[serde(default)]
    input_modalities: Vec<InputModalityShape>,
    model_specialty: Option<String>,
    multi_agent_version: Option<MultiAgentVersionShape>,
    #[serde(default)]
    service_tiers: Vec<Obj<ServiceTierShape>>,
    #[serde(default)]
    supports_personality: bool,
    upgrade: Option<String>,
    upgrade_info: Option<Obj<UpgradeInfoShape>>,
}

/// `ReasoningEffort`: a non-empty string.
#[derive(Deserialize)]
#[serde(try_from = "String")]
struct ReasoningEffort;

impl TryFrom<String> for ReasoningEffort {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty() {
            Err("an empty reasoning effort")
        } else {
            Ok(ReasoningEffort)
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct ReasoningEffortOptionShape {
    description: String,
    reasoning_effort: ReasoningEffort,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct AvailabilityNuxShape {
    message: String,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct AccessProgramsShape {
    cyber: Vec<CyberAccessProgramShape>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum CyberAccessProgramShape {
    Standard,
    DaybreakBlue,
    DaybreakRed,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum InputModalityShape {
    Text,
    Image,
    Audio,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum MultiAgentVersionShape {
    Disabled,
    V1,
    V2,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct ServiceTierShape {
    description: String,
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct UpgradeInfoShape {
    migration_markdown: Option<String>,
    model: String,
    model_link: Option<String>,
    retirement_at: Option<i64>,
    upgrade_copy: Option<String>,
}

/// Each entry is checked as Codex sent it, then has an instance's private home replaced before
/// it is mapped (names are reformatted, so a later pass would miss it); a model whose id named
/// the home keeps the marker in its slug and is left out by `without_private_home`.
async fn all_models(
    conn: &Connection,
    redact: &Redactor,
) -> Result<Vec<ServerProviderModel>, String> {
    let mut models = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let params = match &cursor {
            Some(c) => json!({ "cursor": c }),
            None => json!({}),
        };
        let page = conn
            .request_value("model/list", &params)
            .await
            .map_err(|e| format!("model/list: {e}"))?;
        let data = page
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| "model/list answered without data".to_string())?;
        // Every entry must match the pinned schema: a partial catalog is not a catalog.
        for entry in data {
            decodes_as::<ModelShape>(entry)
                .map_err(|e| format!("model/list answered an unreadable model: {e}"))?;
            let entry = redact.value(entry.clone());
            models.push(
                model_from_codex(&entry)
                    .ok_or_else(|| "model/list answered an unreadable model".to_string())?,
            );
        }
        cursor = match page.get("nextCursor") {
            None | Some(Value::Null) => None,
            Some(Value::String(c)) => (!c.is_empty()).then(|| c.clone()),
            Some(_) => return Err("model/list answered an unreadable nextCursor".into()),
        };
        if cursor.is_none() {
            return Ok(models);
        }
    }
}

/// v1 `requestCodexChatGptModels`: Codex tailors the catalog to its client and refreshes it
/// online at startup; wait (bounded) for a `models_cache.json` newer than this process, then list
/// again.
async fn chatgpt_models(
    conn: &Connection,
    codex_home: Option<&str>,
    spawned_at_ms: i64,
    deadline: Instant,
    redact: &Redactor,
) -> Result<Option<Vec<ServerProviderModel>>, String> {
    let Some(models) = deadline_models(conn, deadline, redact).await? else {
        return Ok(None);
    };
    let Some(home) = codex_home else {
        return Ok(Some(models));
    };
    let cache = Path::new(home).join("models_cache.json");
    let refresh_until = deadline.min(Instant::now() + CATALOG_REFRESH_TIMEOUT);
    loop {
        if cache_fetched_at_ms(&cache).is_some_and(|at| at >= spawned_at_ms) {
            break;
        }
        if Instant::now() + CATALOG_REFRESH_POLL > refresh_until {
            // v1: "Codex did not refresh its model catalog in time; using the cached catalog."
            return Ok(Some(models));
        }
        tokio::time::sleep(CATALOG_REFRESH_POLL).await;
    }
    Ok(Some(
        deadline_models(conn, deadline, redact)
            .await?
            .unwrap_or(models),
    ))
}

fn cache_fetched_at_ms(path: &Path) -> Option<i64> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    parse_rfc3339_ms(value.get("fetched_at")?.as_str()?)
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
        let models = preferred_default(models.clone());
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
        models: models.unwrap_or_default(),
        checked_at,
        message,
    }
}

/// Whether `OPENAI_API_KEY` is non-empty in the launch environment (overrides stored credentials,
/// so `account/logout` cannot clear it).
fn has_env_openai_api_key(options: &CodexEngineOptions) -> bool {
    if let Some((_, val)) = options
        .env_set
        .iter()
        .rev()
        .find(|(k, _)| k == "OPENAI_API_KEY")
    {
        return !val.to_string_lossy().trim().is_empty();
    }
    std::env::var("OPENAI_API_KEY")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
}

/// v1 `accountProbeStatus` (CodexProviderAccount.ts:133-170).
fn account_status(
    account: &AccountResponse,
    effective_base_url: Option<&str>,
    login_hint: LoginHint,
    env_api_key: bool,
) -> (ServerProviderState, ServerProviderAuth, Option<String>) {
    if account.account.is_none()
        && account.requires_openai_auth
        && !routes_away_from_openai(effective_base_url)
    {
        let message = match login_hint {
            LoginHint::Instance => "Codex CLI is not authenticated for this provider instance. Sign in to this instance and try again.".into(),
            LoginHint::Home(None) => "Codex CLI is not authenticated. Run `codex login` and try again.".into(),
            LoginHint::Home(Some(home)) => format!(
                "Codex CLI is not authenticated. Run `codex login` with CODEX_HOME set to {} and try again.",
                serde_json::to_string(&home).unwrap_or(home)
            ),
        };
        let mut unauthenticated = auth(ServerProviderAuthStatus::Unauthenticated);
        unauthenticated.can_logout = Some(false);
        return (ServerProviderState::Error, unauthenticated, Some(message));
    }
    let mut auth = auth(if account.account.is_some() {
        ServerProviderAuthStatus::Authenticated
    } else {
        ServerProviderAuthStatus::Unknown
    });
    if let Some(a) = &account.account {
        let kind = a
            .get("type")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|k| !k.is_empty());
        auth.auth_type = kind.map(str::to_string);
        auth.label = match kind {
            Some("apiKey") => Some("OpenAI API Key".into()),
            Some("amazonBedrock") => Some("Amazon Bedrock".into()),
            Some("chatgpt") => {
                plan_label(a.get("planType").and_then(Value::as_str)).map(str::to_string)
            }
            _ => None,
        };
        if kind == Some("chatgpt") {
            // v1 `...(authEmail ? { email } : {})` (CodexProviderAccount.ts:145-153): an empty one is omitted.
            auth.email = a
                .get("email")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|e| !e.is_empty())
                .map(str::to_string);
        }
        auth.can_logout = Some(match kind {
            Some("chatgpt") => true,
            Some("apiKey") => !env_api_key,
            _ => false,
        });
    } else {
        auth.can_logout = Some(false);
    }
    (ServerProviderState::Ready, auth, None)
}

fn auth(status: ServerProviderAuthStatus) -> ServerProviderAuth {
    ServerProviderAuth {
        status,
        auth_type: None,
        label: None,
        email: None,
        action: None,
        can_logout: None,
        subscription_sharing: None,
        profile_id: None,
        workspace_id: None,
        endpoint: None,
    }
}

/// v1 `codexPlanLabel`.
fn plan_label(plan: Option<&str>) -> Option<&'static str> {
    Some(match plan? {
        "free" => "ChatGPT Free Subscription",
        "go" => "ChatGPT Go Subscription",
        "plus" => "ChatGPT Plus Subscription",
        "pro" => "ChatGPT Pro 200 Subscription",
        "prolite" => "ChatGPT Pro 100 Subscription",
        "promax" => "ChatGPT Pro 500 Subscription",
        "self_serve_business_prolite" => "ChatGPT Business Premium Subscription",
        "team" | "self_serve_business_usage_based" | "business" => "ChatGPT Business Subscription",
        "ent26" | "enterprise_cbp_automation" | "enterprise_cbp_usage_based" | "enterprise" => {
            "ChatGPT Enterprise Subscription"
        }
        "edu" | "edu_plus" | "edu_pro" => "ChatGPT Edu Subscription",
        "unknown" => "ChatGPT Subscription",
        _ => return None,
    })
}

/// CODEX_HOME the factory sets for Codex, for the sign-in hint.
fn codex_home_setting(options: &CodexEngineOptions) -> Option<String> {
    options
        .env_set
        .iter()
        .rev()
        .find(|(k, _)| k == "CODEX_HOME")
        .map(|(_, v)| v.to_string_lossy().into_owned())
}

/// WHATWG URL parsing (the `url` crate, as v1's `new URL`: percent-decoding, IPv4 forms, IPv6,
/// UTS46/IDNA). `None` where `new URL` throws.
fn parse_url(text: &str) -> Option<url::Url> {
    url::Url::parse(text).ok()
}

/// v1 `url.hostname` (IPv6 keeps its brackets; IDNA hosts are punycode).
fn hostname(url: &url::Url) -> &str {
    url.host_str().unwrap_or("")
}

/// v1 `url.origin`.
fn origin(url: &url::Url) -> String {
    url.origin().ascii_serialization()
}

/// v1 `/^https?:$/.test(url.protocol)`.
fn is_http(url: &url::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// v1 `readEffectiveBaseUrl` (OpenCodexRoute.ts:151-178): configuration wins only where the
/// selected provider's endpoint is actually observable.
fn read_effective_base_url(config: &Value, env_openai_base_url: Option<&str>) -> Option<String> {
    let root = config.as_object()?;
    let provider = match root.get("model_provider") {
        None | Some(Value::Null) => Value::from("openai"),
        Some(v) => v.clone(),
    };
    let selected = provider
        .as_str()
        .and_then(|p| root.get("model_providers")?.get(p))
        .filter(|v| v.is_object());
    let non_null = |v: Option<&Value>| v.filter(|v| !v.is_null()).cloned();
    let configured = non_null(root.get("openai_base_url"))
        .or_else(|| non_null(selected.and_then(|s| s.get("base_url"))));
    let is_openai = provider.as_str() == Some("openai");
    if is_openai
        && let Some(env) = env_openai_base_url
        && configured.as_ref().and_then(Value::as_str) != Some(env)
    {
        return None;
    }
    let base = if is_openai {
        configured.unwrap_or_else(|| Value::from("https://api.openai.com/v1"))
    } else {
        non_null(selected.and_then(|s| s.get("base_url")))?
    };
    let url = parse_url(base.as_str()?)?;
    // `url.username || url.password || url.search || url.hash`: an empty "?" or "#" is "" in JS.
    if !url.username().is_empty()
        || url.password().is_some_and(|p| !p.is_empty())
        || url.query().is_some_and(|q| !q.is_empty())
        || url.fragment().is_some_and(|f| !f.is_empty())
    {
        return None;
    }
    Some(url.as_str().trim_end_matches('/').to_string())
}

/// v1 `routesAwayFromOpenAi`.
fn routes_away_from_openai(effective_base_url: Option<&str>) -> bool {
    let Some(url) = effective_base_url.and_then(parse_url) else {
        return false;
    };
    let host = hostname(&url).trim_end_matches('.');
    !host.is_empty()
        && !["openai.com", "chatgpt.com"]
            .iter()
            .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// v1 `codexRouteBaseUrl`: `Some(None)` is Codex's auth-dependent OpenAI default; `None` a
/// route that cannot be read.
fn route_base_url(config: &Value) -> Option<Option<String>> {
    let root = config.as_object()?;
    let text = |v: Option<&Value>| -> Option<Option<String>> {
        match v {
            None | Some(Value::Null) => Some(None),
            Some(Value::String(s)) => Some(Some(s.clone())),
            Some(_) => None,
        }
    };
    let provider = match root.get("model_provider") {
        None | Some(Value::Null) => "openai".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return None,
    };
    if provider == "openai" {
        return Some(text(root.get("openai_base_url"))?.filter(|s| !s.is_empty()));
    }
    let entry = root.get("model_providers")?.get(&provider)?;
    text(entry.get("base_url"))
}

/// v1 `routesToNativeOpenai`.
fn routes_to_native_openai(config: &Value) -> bool {
    match route_base_url(config) {
        None => false,
        Some(None) => true,
        Some(Some(base)) => parse_url(&base).is_some_and(|u| {
            u.scheme() == "https" && matches!(hostname(&u), "api.openai.com" | "chatgpt.com")
        }),
    }
}

/// v1 `codexCustomEndpoint`: the origin of a custom endpoint Codex sends model requests to.
fn custom_endpoint(config: &Value) -> Option<String> {
    let base = route_base_url(config)??;
    let url = parse_url(&base)?;
    (is_http(&url) && !routes_to_native_openai(config)).then(|| origin(&url))
}

/// v1 `codexEndpoint`: the configured endpoint, else the effective route's when it leaves OpenAI.
fn codex_endpoint(config: Option<&Value>, effective_base_url: Option<&str>) -> Option<String> {
    let custom = config.and_then(custom_endpoint);
    if custom.is_some() || !routes_away_from_openai(effective_base_url) {
        return custom;
    }
    parse_url(effective_base_url?)
        .filter(is_http)
        .map(|u| origin(&u))
}

/// Where a session's model requests go, as far as the Codex sign-in's own limits are concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UsageRoute {
    /// Codex's own OpenAI or ChatGPT service: the sign-in's limits gate the session.
    Native,
    /// Another endpoint (OpenCodex, a gateway, a local model): the sign-in's limits do not gate
    /// the session. Holds what to name it: an origin (never a path, query or credentials), else
    /// a generic name.
    Routed(String),
}

/// The route of a session from its `config/read` answer for the session's cwd and the
/// `OPENAI_BASE_URL` its Codex process sees; None when the answer is unreadable. The probe's
/// rule (usage_from_snapshot, v1 `codexRoutesSpendNativeQuota`): only a config that routes to
/// native OpenAI keeps the sign-in's limits. `OPENAI_BASE_URL` counts only where the config
/// leaves Codex's built-in provider on its default endpoint, the one place it can apply, and
/// keeps them only when it names native OpenAI the same way (`routes_to_native_openai`).
pub(crate) fn session_usage_route(
    answer: Value,
    env_openai_base_url: Option<&str>,
) -> Option<UsageRoute> {
    let config = read_config(answer)?;
    if !routes_to_native_openai(&config) {
        let named = custom_endpoint(&config).unwrap_or_else(|| "a custom model provider".into());
        return Some(UsageRoute::Routed(named));
    }
    if route_base_url(&config) == Some(None)
        && let Some(env) = env_openai_base_url.filter(|e| !e.trim().is_empty())
        && !parse_url(env).is_some_and(|u| {
            u.scheme() == "https" && matches!(hostname(&u), "api.openai.com" | "chatgpt.com")
        })
    {
        let named = parse_url(env)
            .filter(is_http)
            .map(|u| origin(&u))
            .unwrap_or_else(|| "a custom OpenAI endpoint".into());
        return Some(UsageRoute::Routed(named));
    }
    Some(UsageRoute::Native)
}

const REASONING_LABELS: [(&str, &str); 8] = [
    ("none", "None"),
    ("minimal", "Minimal"),
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "Extra High"),
    ("max", "Max"),
    ("ultra", "Ultra"),
];
const DEFAULT_SERVICE_TIER: &str = "default";

fn label_for(table: &[(&str, &str)], id: &str) -> String {
    table
        .iter()
        .find(|(k, _)| *k == id)
        .map_or_else(|| id.to_string(), |(_, v)| (*v).to_string())
}

/// v1 `codexModelFamily`.
fn model_family(slug: &str) -> &str {
    if slug.starts_with("openai.gpt-") {
        &slug["openai.".len()..]
    } else {
        slug
    }
}

/// v1 `formatCodexModelName`: leading "gpt" -> "GPT", every "-x" -> "-X".
pub fn format_model_name(name: &str) -> String {
    let name = match name.get(..3) {
        Some(prefix) if prefix.eq_ignore_ascii_case("gpt") => format!("GPT{}", &name[3..]),
        _ => name.to_string(),
    };
    let mut out = String::with_capacity(name.len());
    let mut after_dash = false;
    for c in name.chars() {
        if after_dash && c.is_ascii_lowercase() {
            out.push(c.to_ascii_uppercase());
        } else {
            out.push(c);
        }
        after_dash = c == '-';
    }
    out
}

fn choice(
    id: &str,
    label: String,
    description: Option<String>,
    is_default: bool,
) -> ProviderOptionChoice {
    ProviderOptionChoice {
        id: id.to_string(),
        label,
        description,
        is_default: is_default.then_some(true),
    }
}

fn select(
    id: &str,
    label: &str,
    options: Vec<ProviderOptionChoice>,
    current: Option<String>,
) -> ProviderOptionDescriptor {
    ProviderOptionDescriptor::Select {
        id: id.into(),
        label: label.into(),
        description: None,
        options,
        current_value: current,
        prompt_injected_values: None,
        role: None,
    }
}

/// v1 `parseCodexModelListResponse` + `mapCodexModelCapabilities` for one model/list entry.
pub fn model_from_codex(model: &Value) -> Option<ServerProviderModel> {
    let slug = model.get("model")?.as_str()?.to_string();
    let display = model
        .get("displayName")
        .and_then(Value::as_str)
        .unwrap_or(&slug)
        .to_string();
    let mut descriptors = Vec::new();
    // v1 codexDefaultReasoningEffortOverride: gpt-6-astra defaults to medium.
    let default_effort = if model_family(&slug) == "gpt-6-astra" {
        Some("medium")
    } else {
        model.get("defaultReasoningEffort").and_then(Value::as_str)
    };
    let efforts: Vec<&str> = model
        .get("supportedReasoningEfforts")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|e| e.get("reasoningEffort").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    if !efforts.is_empty() {
        let current = efforts
            .iter()
            .find(|e| Some(**e) == default_effort)
            .map(|e| e.to_string());
        let options = efforts
            .iter()
            .map(|e| {
                choice(
                    e,
                    label_for(&REASONING_LABELS, e),
                    None,
                    Some(*e) == default_effort,
                )
            })
            .collect();
        descriptors.push(select("reasoningEffort", "Reasoning", options, current));
    }
    let tiers: Vec<(String, String, String)> =
        match model.get("serviceTiers").and_then(Value::as_array) {
            Some(t) if !t.is_empty() => t
                .iter()
                .filter_map(|t| {
                    Some((
                        t.get("id")?.as_str()?.to_string(),
                        t.get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        t.get("description")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    ))
                })
                .collect(),
            _ => model
                .get("additionalSpeedTiers")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(|id| {
                            (
                                id.to_string(),
                                if id == "fast" {
                                    "Fast".into()
                                } else {
                                    id.to_string()
                                },
                                String::new(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
        };
    if !tiers.is_empty() {
        let catalog_default = model
            .get("defaultServiceTier")
            .and_then(Value::as_str)
            .filter(|d| tiers.iter().any(|(id, _, _)| id == d));
        let default_tier = catalog_default.unwrap_or(DEFAULT_SERVICE_TIER).to_string();
        let mut options = vec![choice(
            DEFAULT_SERVICE_TIER,
            "Standard".into(),
            None,
            default_tier == DEFAULT_SERVICE_TIER,
        )];
        for (id, name, description) in &tiers {
            let description = if id == "ultrafast" {
                "Even faster, more expensive".to_string()
            } else {
                description.clone()
            };
            options.push(choice(
                id,
                name.clone(),
                (!description.is_empty()).then_some(description),
                *id == default_tier,
            ));
        }
        descriptors.push(select(
            "serviceTier",
            "Service Tier",
            options,
            Some(default_tier),
        ));
    }
    let programs: Vec<&str> = model
        .pointer("/availableAccessPrograms/cyber")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !programs.is_empty() {
        let has_standard = programs.contains(&"standard");
        let default_program = if has_standard {
            "standard"
        } else {
            programs[0]
        };
        let listed: Vec<&str> = if has_standard {
            programs.clone()
        } else {
            std::iter::once("standard")
                .chain(programs.iter().copied())
                .collect()
        };
        let labels = [
            ("standard", "Standard"),
            ("daybreakBlue", "Daybreak Blue"),
            ("daybreakRed", "Daybreak Red"),
        ];
        let options = listed
            .iter()
            .map(|p| choice(p, label_for(&labels, p), None, *p == default_program))
            .collect();
        descriptors.push(select(
            "cyberAccessProgram",
            "Cyber Access",
            options,
            Some(default_program.to_string()),
        ));
    }
    Some(ServerProviderModel {
        slug,
        name: format_model_name(&display),
        short_name: None,
        sub_provider: None,
        aliases: None,
        badge: None,
        is_custom: false,
        is_default: model
            .get("isDefault")
            .and_then(Value::as_bool)
            .filter(|d| *d),
        is_legacy: None,
        supports_text_generation: None,
        capabilities: Some(ModelCapabilities {
            option_descriptors: Some(descriptors),
            video_input: None,
        }),
    })
}

/// v1 `applyPreferredCodexDefaultModel`.
fn preferred_default(mut models: Vec<ServerProviderModel>) -> Vec<ServerProviderModel> {
    let preferred = PREFERRED_DEFAULT_MODELS.iter().find_map(|family| {
        models
            .iter()
            .find(|m| !m.is_custom && model_family(&m.slug) == *family)
            .map(|m| m.slug.clone())
    });
    if let Some(slug) = preferred {
        for model in &mut models {
            model.is_default = (model.slug == slug).then_some(true);
        }
    }
    models
}

fn map_descriptors(
    models: Vec<ServerProviderModel>,
    mut update: impl FnMut(
        Vec<ProviderOptionDescriptor>,
        &ServerProviderModel,
    ) -> Vec<ProviderOptionDescriptor>,
) -> Vec<ServerProviderModel> {
    models
        .into_iter()
        .map(|mut model| {
            if let Some(descriptors) = model
                .capabilities
                .as_mut()
                .and_then(|c| c.option_descriptors.take())
            {
                let updated = update(descriptors, &model);
                if let Some(c) = model.capabilities.as_mut() {
                    c.option_descriptors = Some(updated);
                }
            }
            model
        })
        .collect()
}

/// v1 `withConfiguredSelectDefault`.
fn with_select_default(
    models: Vec<ServerProviderModel>,
    descriptor_id: &str,
    pick: impl Fn(&[ProviderOptionChoice]) -> Option<String>,
) -> Vec<ServerProviderModel> {
    map_descriptors(models, |descriptors, _| {
        descriptors
            .into_iter()
            .map(|descriptor| match descriptor {
                ProviderOptionDescriptor::Select {
                    id,
                    label,
                    description,
                    options,
                    current_value,
                    prompt_injected_values,
                    role,
                } if id == descriptor_id => {
                    let Some(value) = pick(&options) else {
                        return ProviderOptionDescriptor::Select {
                            id,
                            label,
                            description,
                            options,
                            current_value,
                            prompt_injected_values,
                            role,
                        };
                    };
                    let options = options
                        .into_iter()
                        .map(|mut o| {
                            o.is_default = (o.id == value).then_some(true);
                            o
                        })
                        .collect();
                    ProviderOptionDescriptor::Select {
                        id,
                        label,
                        description,
                        options,
                        current_value: Some(value),
                        prompt_injected_values,
                        role,
                    }
                }
                other => other,
            })
            .collect()
    })
}

/// v1 `applyConfiguredCodexServiceTier`.
fn configured_service_tier(
    models: Vec<ServerProviderModel>,
    tier: Option<&str>,
) -> Vec<ServerProviderModel> {
    let Some(tier) = tier.filter(|t| !t.is_empty()) else {
        return models;
    };
    with_select_default(models, "serviceTier", |options| {
        options
            .iter()
            .find(|o| o.id == tier || (tier == "fast" && o.id == "priority"))
            .map(|o| o.id.clone())
    })
}

/// v1 `CodexCyberAccessConfig` (CodexProvider.ts:97-107): `daybreak` and
/// `features.api_key_cyber_access_programs`, each absent, null or a boolean; other fields tolerated.
#[derive(Deserialize)]
struct CyberAccessConfig {
    #[serde(default)]
    daybreak: Option<bool>,
    #[serde(default)]
    features: Option<Obj<CyberAccessFeatures>>,
}

#[derive(Deserialize)]
struct CyberAccessFeatures {
    #[serde(default)]
    api_key_cyber_access_programs: Option<bool>,
}

/// v1 `applyConfiguredCodexCyberAccess` with the snapshot's daybreak and API-key program flags
/// (CodexProvider.ts:603-608).
fn configured_cyber_access(
    models: Vec<ServerProviderModel>,
    account: &AccountResponse,
    config: Option<&Value>,
) -> Vec<ServerProviderModel> {
    // v1 decodeCodexCyberAccessConfig (CodexProvider.ts:97-107): the two fields are decoded
    // together; a mistyped one drops both (daybreak off, programs not ruled out), as v1 does at
    // CodexProvider.ts:603-617.
    let cyber = config.and_then(|c| {
        serde_json::from_value::<Obj<CyberAccessConfig>>(c.clone())
            .ok()
            .map(|Obj(c)| c)
    });
    let daybreak: Option<bool> =
        config.map(|_| cyber.as_ref().and_then(|c| c.daybreak) == Some(true));
    let programs_unavailable = account.account_type() == Some("apiKey")
        && (config.is_none()
            || cyber
                .as_ref()
                .and_then(|c| c.features.as_ref())
                .and_then(|Obj(f)| f.api_key_cyber_access_programs)
                == Some(false));
    let offered = map_descriptors(models, |descriptors, model| {
        descriptors
            .into_iter()
            .filter_map(|descriptor| match descriptor {
                ProviderOptionDescriptor::Select { ref id, .. } if id == "cyberAccessProgram" => {
                    if model.is_custom || programs_unavailable {
                        return None;
                    }
                    if daybreak.is_some() {
                        return Some(descriptor);
                    }
                    let ProviderOptionDescriptor::Select {
                        id,
                        label,
                        description,
                        options,
                        prompt_injected_values,
                        role,
                        ..
                    } = descriptor
                    else {
                        unreachable!()
                    };
                    let options = options
                        .into_iter()
                        .map(|mut o| {
                            o.is_default = None;
                            o
                        })
                        .collect();
                    Some(ProviderOptionDescriptor::Select {
                        id,
                        label,
                        description,
                        options,
                        current_value: None,
                        prompt_injected_values,
                        role,
                    })
                }
                other => Some(other),
            })
            .collect()
    });
    if daybreak != Some(true) {
        return offered;
    }
    with_select_default(offered, "cyberAccessProgram", |options| {
        ["daybreakBlue", "daybreakRed"]
            .iter()
            .find(|p| options.iter().any(|o| o.id == **p))
            .map(|p| (*p).to_string())
    })
}

pub(crate) fn version_from_user_agent(user_agent: &str) -> Option<String> {
    let after = &user_agent[user_agent.find('/')? + 1..];
    let version: String = after.chars().take_while(|c| !c.is_whitespace()).collect();
    (!version.is_empty()).then_some(version)
}

/// v1 `CODEX_CLI_VERSION_PATTERN`: `codex-cli 0.159.0`, prereleases and builds kept.
pub fn version_from_cli_output(stdout: &str) -> Option<String> {
    // v1 CODEX_CLI_VERSION_PATTERN (CodexProvider.ts:119-120):
    // v?(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?) as a whole word.
    let suffix_char = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
    stdout.split_whitespace().find_map(|word| {
        let word = word.strip_prefix('v').unwrap_or(word);
        let core_end = word.find(['-', '+']).unwrap_or(word.len());
        let parts: Vec<&str> = word[..core_end].split('.').collect();
        let core = parts.len() == 3
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        let mut rest = &word[core_end..];
        if let Some(pre) = rest.strip_prefix('-') {
            let end = pre.find('+').unwrap_or(pre.len());
            if end == 0 || !pre[..end].chars().all(suffix_char) {
                return None;
            }
            rest = &pre[end..];
        }
        if let Some(build) = rest.strip_prefix('+') {
            if build.is_empty() || !build.chars().all(suffix_char) {
                return None;
            }
            rest = "";
        }
        (core && rest.is_empty()).then(|| word.to_string())
    })
}

/// v1 `probeCodexCliVersion` then the failure result.
async fn failure_after_version(
    options: &CodexEngineOptions,
    program: &Path,
    cwd: &Path,
    checked_at: String,
    binary_path: Option<String>,
    message: String,
) -> ProviderProbeResult {
    match cli_version(options, program, cwd, binary_path.as_deref()).await {
        Err(()) => failed(
            checked_at,
            false,
            Some(ServerProviderCli::Missing),
            None,
            binary_path,
            could_not_start(program),
        ),
        Ok(Some(version)) => failed(
            checked_at,
            true,
            Some(ServerProviderCli::Present),
            Some(version),
            binary_path,
            message,
        ),
        Ok(None) => failed(checked_at, true, None, None, binary_path, message),
    }
}

/// `codex --version` in its own process group, ended on every outcome (v1 runs it scoped with
/// a forced kill). `Err(())` = the command is missing; `Ok(None)` = no usable answer.
async fn cli_version(
    options: &CodexEngineOptions,
    program: &Path,
    cwd: &Path,
    binary_path: Option<&str>,
) -> Result<Option<String>, ()> {
    let mut launch = Launch::new(program)
        .without_host_identity()
        .arg("--version");
    launch.cwd = Some(cwd.to_path_buf());
    launch.kill_grace = FORCE_KILL_AFTER;
    launch.env_set.extend(options.env_set.iter().cloned());
    let mut child = match ChildProcess::spawn(&launch) {
        Ok(child) => child,
        Err(error) if command_missing(&error, binary_path, cwd) => return Err(()),
        Err(_) => return Ok(None),
    };
    // Nothing is written to it; a program waiting on stdin sees end of input at once.
    drop(child.take_stdin());
    let stdout = child.take_stdout();
    let read = async move {
        let mut out = Vec::new();
        if let Some(stdout) = stdout {
            let mut limited = stdout.take(MAX_VERSION_STDOUT_BYTES);
            let _ = limited.read_to_end(&mut out).await;
            // Drain any remaining bytes into a fixed scratch buffer (within VERSION_TIMEOUT) so a
            // finite noisy CLI does not exit non-zero on SIGPIPE after the 64 KiB cap.
            let mut rest = limited.into_inner();
            let mut discard = [0u8; 4096];
            while matches!(rest.read(&mut discard).await, Ok(n) if n > 0) {}
        }
        out
    };
    let output = tokio::time::timeout(VERSION_TIMEOUT, read).await;
    let summary = match output {
        Ok(_) => child.shutdown().await,
        Err(_) => child.terminate_group().await,
    };
    let Ok(output) = output else {
        return Ok(None);
    };
    if !summary.status.is_some_and(|s| s.success()) {
        return Ok(None);
    }
    Ok(version_from_cli_output(&String::from_utf8_lossy(&output))
        .or_else(|| version_from_cli_output(&child.stderr_tail())))
}

fn could_not_start(program: &Path) -> String {
    let shown = program.display().to_string();
    format!(
        "Could not start Codex CLI (\u{60}{shown}\u{60}). Check Settings → Providers → Codex → Binary path on the server.{}",
        if shown == "codex" {
            " Installing ChatGPT or Codex desktop may not add codex to PATH."
        } else {
            " Make sure the configured executable exists and can be run."
        }
    )
}

fn failed(
    checked_at: String,
    installed: bool,
    cli: Option<ServerProviderCli>,
    version: Option<String>,
    binary_path: Option<String>,
    message: String,
) -> ProviderProbeResult {
    ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed,
        version,
        installed_version: None,
        cli,
        binary_path,
        status: ServerProviderState::Error,
        auth: auth(ServerProviderAuthStatus::Unknown),
        models: Vec::new(),
        checked_at,
        message: Some(message),
    }
}

/// The executable the probe runs: the path as given when it has a directory, else the first
/// match on PATH (the factory's PATH override first). On Windows it is exactly the file
/// [crate::process::resolve_program] starts (PATHEXT, native .exe/.com only), and None
/// where the spawn refuses (a miss, a script, a drive-relative `C:codex`).
pub(crate) fn resolve_binary(program: &Path, options: &CodexEngineOptions) -> Option<String> {
    let path_setting = || {
        options
            .env_set
            .iter()
            .rev()
            .find(|(k, _)| k == "PATH")
            .map(|(_, v)| v.clone())
            .or_else(|| std::env::var_os("PATH"))
    };
    if cfg!(windows) {
        return crate::process::resolve_program(program, path_setting().as_deref(), None)
            .ok()
            .filter(|p| p.is_file())
            .map(|p| p.display().to_string());
    }
    if program.components().count() > 1 {
        return program.is_file().then(|| program.display().to_string());
    }
    let path = path_setting()?;
    goat2_engine_api::path_env::executable_folders(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable(candidate))
        .map(|p: PathBuf| p.display().to_string())
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// RFC 3339 UTC with milliseconds, as v1 `DateTime.formatIso`.
pub use goat2_engine_api::now_rfc3339 as rfc3339_now;
pub use goat2_engine_api::parse_rfc3339_ms;
pub use goat2_engine_api::rfc3339_ms as format_rfc3339_ms;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skills_list_prefers_exact_cwd_and_flattens_when_absent() {
        let value = json!({"data": [
            {"cwd":"/one", "skills":[{"name":"first", "path":"/one/SKILL.md", "enabled":true}]},
            {"cwd":"/two", "skills":[{"name":"second", "path":"/two/SKILL.md", "enabled":true, "interface":{"displayName":"Second", "shortDescription":"Short"}}]}
        ]});
        let exact = parse_skills_list(&value, "/two").unwrap();
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].name, "second");
        assert_eq!(exact[0].display_name.as_deref(), Some("Second"));
        assert_eq!(exact[0].short_description.as_deref(), Some("Short"));
        assert_eq!(parse_skills_list(&value, "/other").unwrap().len(), 2);
        assert!(
            parse_skills_list(&json!({"data": []}), "/other")
                .unwrap()
                .is_empty()
        );
        assert!(parse_skills_list(&json!({"data": "invalid"}), "/two").is_err());
    }

    #[test]
    fn private_home_skill_paths_use_distinct_stable_scoped_uris() {
        let layout = HomeLayout::AuthOverlay {
            shared: "/shared".into(),
            effective: "/private".into(),
        };
        let redactor = Redactor::for_layout(Some(&layout));
        let value = json!({"data":[{"cwd":"/work","skills":[
            {"name":"first","path":"/private/skills/first/SKILL.md","enabled":true},
            {"name":"second","path":"/private/plugins/p/second/SKILL.md","enabled":true},
            {"name":"shared","path":"/shared/skills/shared/SKILL.md","enabled":true}
        ]}]});
        let mut skills = parse_skills_list(&value, "/work").unwrap();
        sanitize_skill_paths(&mut skills, &redactor).unwrap();
        assert_eq!(skills[0].path, "codex://skill/first");
        assert_eq!(skills[0].scope.as_deref(), Some("user"));
        assert_eq!(skills[1].path, "codex://skill/second");
        assert_eq!(skills[1].scope.as_deref(), Some("plugin"));
        assert_eq!(skills[2].path, "/shared/skills/shared/SKILL.md");
        assert!(!serde_json::to_string(&skills).unwrap().contains("/private"));
    }

    #[test]
    fn codex_advertises_only_implemented_commands() {
        let normal = codex_commands(false);
        assert_eq!(
            serde_json::to_value(&normal).unwrap(),
            json!([
                {"name":"compact","description":"Summarize the conversation and reduce context usage"},
                {"name":"goal","description":"Set a goal Codex keeps working toward until it is done","input":{"hint":"Objective, or pause, resume, clear"}}
            ])
        );
        assert_eq!(
            normal.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["compact", "goal"]
        );
        assert_eq!(
            codex_commands(true)
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            ["compact", "goal"]
        );
    }

    #[test]
    fn time_round_trips() {
        assert_eq!(format_rfc3339_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            format_rfc3339_ms(1_795_872_371_052),
            "2026-11-28T13:26:11.052Z"
        );
        assert_eq!(
            parse_rfc3339_ms("2026-11-28T13:26:11.052Z"),
            Some(1_795_872_371_052)
        );
        assert_eq!(
            parse_rfc3339_ms("2026-11-28T22:26:11.052+09:00"),
            Some(1_795_872_371_052)
        );
        assert_eq!(
            parse_rfc3339_ms("2026-11-28T13:26:11.052123Z"),
            Some(1_795_872_371_052)
        );
        assert_eq!(parse_rfc3339_ms("not a time"), None);
    }

    #[test]
    fn versions() {
        assert_eq!(
            version_from_user_agent("codex_cli_rs/0.167.0 (Mac OS 26.1.0; arm64) vscode/1.0"),
            Some("0.167.0".into())
        );
        assert_eq!(
            version_from_cli_output("codex-cli 0.167.0\n"),
            Some("0.167.0".into())
        );
        assert_eq!(
            version_from_cli_output("codex-cli 0.160.0-alpha.1"),
            Some("0.160.0-alpha.1".into())
        );
        assert_eq!(
            version_from_cli_output("0.1.4161006"),
            Some("0.1.4161006".into())
        );
        assert_eq!(version_from_cli_output("no version here"), None);
        // v1's pattern: non-empty suffixes of [0-9A-Za-z.-] only.
        for bad in [
            "1.2.3-",
            "1.2.3+",
            "1.2.3-a_b",
            "1.2.3+x+y",
            "1.2.3-a+",
            "1.2",
        ] {
            assert_eq!(version_from_cli_output(bad), None, "{bad}");
        }
        assert_eq!(
            version_from_cli_output("codex v0.168.0-rc.1+build-7 extra"),
            Some("0.168.0-rc.1+build-7".into())
        );
    }

    #[test]
    fn names_and_endpoints() {
        assert_eq!(format_model_name("gpt-6.1-terra"), "GPT-6.1-Terra");
        assert_eq!(format_model_name("o3-mini"), "o3-Mini");
        assert_eq!(custom_endpoint(&json!({})), None);
        assert_eq!(
            custom_endpoint(&json!({"openai_base_url": "https://api.openai.com/v1"})),
            None
        );
        assert_eq!(
            custom_endpoint(&json!({"openai_base_url": "http://127.0.0.1:8080/v1"})),
            Some("http://127.0.0.1:8080".into())
        );
        assert_eq!(
            custom_endpoint(
                &json!({"model_provider": "azure", "model_providers": {"azure": {"base_url": "https://x.example.com/openai"}}})
            ),
            Some("https://x.example.com".into())
        );
    }
    #[test]
    fn account_answers_follow_the_pinned_schema() {
        let ok = |v: Value| decodes_as::<AccountResponseShape>(&v).is_ok();
        // Accepted: no account, each variant, a ChatGPT email that is null, defaulted and
        // nullable fields absent, complete workspace routing, unknown fields.
        for good in [
            json!({"account": null, "requiresOpenaiAuth": true}),
            json!({"requiresOpenaiAuth": false}),
            json!({"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}),
            json!({"account": {"type": "chatgpt", "email": null, "planType": "pro"}, "requiresOpenaiAuth": true}),
            json!({"account": {"type": "chatgpt", "email": "a@b.c", "planType": "unknown", "workspaceName": "W"}, "requiresOpenaiAuth": true, "future": 1}),
            json!({"account": {"type": "amazonBedrock"}, "requiresOpenaiAuth": false}),
            json!({"account": {"type": "gcp"}, "requiresOpenaiAuth": false}),
            json!({"account": {"type": "apiKey"}, "requiresOpenaiAuth": true, "workspaceRouting": {"accountRoutingOverride": "us_cr", "backendOrigin": "https://x", "chatgptAccountId": "id"}}),
            // v1's leniency where the value is unused (owner decision): any plan, workspace
            // fields unchecked.
            json!({"account": {"type": "chatgpt", "email": null, "planType": "galaxy", "workspaceName": 7}, "requiresOpenaiAuth": true}),
            json!({"account": null, "requiresOpenaiAuth": true, "workspaceRouting": {"backendOrigin": "x"}}),
        ] {
            assert!(ok(good.clone()), "{good}");
        }
        for bad in [
            json!({"account": {"type": "apiKey"}}),
            json!({"account": {}, "requiresOpenaiAuth": true}),
            json!({"account": {"type": "chatgpt", "planType": "pro"}, "requiresOpenaiAuth": true}),
            json!({"account": {"type": "chatgpt", "email": "a@b.c"}, "requiresOpenaiAuth": true}),
            json!({"account": {"type": "chatgpt", "email": 3, "planType": "pro"}, "requiresOpenaiAuth": true}),
            json!({"account": {"type": "amazonBedrock", "usesCodexManagedCredentials": null}, "requiresOpenaiAuth": true}),
            json!({"account": "apiKey", "requiresOpenaiAuth": true}),
            json!({"account": {"type": "chatgpt", "email": null, "planType": 3}, "requiresOpenaiAuth": true}),
            json!({"account": ["apiKey"], "requiresOpenaiAuth": true}),
            json!({"account": ["chatgpt", null, "pro"], "requiresOpenaiAuth": true}),
            json!([null, true]),
        ] {
            assert!(!ok(bad.clone()), "{bad}");
        }
        // v1 omits an empty ChatGPT email (CodexProviderAccount.ts:145-153).
        let email = |e: Value| {
            let a: AccountResponse = serde_json::from_value(
                json!({"account": {"type": "chatgpt", "email": e, "planType": "pro"}, "requiresOpenaiAuth": true}),
            )
            .unwrap();
            account_status(&a, None, LoginHint::Home(None), false)
                .1
                .email
        };
        assert_eq!(email(json!("")), None);
        assert_eq!(email(json!("a@b.c")).as_deref(), Some("a@b.c"));
    }

    #[test]
    fn codex_account_status_sets_can_logout_for_authenticated_stored_sessions() {
        let parse = |v: Value| serde_json::from_value::<AccountResponse>(v).unwrap();
        let chatgpt = parse(
            json!({"account": {"type": "chatgpt", "email": "a@b.c", "planType": "pro"}, "requiresOpenaiAuth": true}),
        );
        assert_eq!(
            account_status(&chatgpt, None, LoginHint::Home(None), false)
                .1
                .can_logout,
            Some(true)
        );
        let api_key = parse(json!({"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}));
        assert_eq!(
            account_status(&api_key, None, LoginHint::Home(None), false)
                .1
                .can_logout,
            Some(true)
        );
        assert_eq!(
            account_status(&api_key, None, LoginHint::Home(None), true)
                .1
                .can_logout,
            Some(false)
        );
        let bedrock = parse(
            json!({"account": {"type": "amazonBedrock", "usesCodexManagedCredentials": true}, "requiresOpenaiAuth": true}),
        );
        assert_eq!(
            account_status(&bedrock, None, LoginHint::Home(None), false)
                .1
                .can_logout,
            Some(false)
        );
        let gcp = parse(json!({"account": {"type": "gcp"}, "requiresOpenaiAuth": true}));
        assert_eq!(
            account_status(&gcp, None, LoginHint::Home(None), false)
                .1
                .can_logout,
            Some(false)
        );
        let external =
            parse(json!({"account": {"type": "customExternal"}, "requiresOpenaiAuth": true}));
        assert_eq!(
            account_status(&external, None, LoginHint::Home(None), false)
                .1
                .can_logout,
            Some(false)
        );
        let signed_out = parse(json!({"account": null, "requiresOpenaiAuth": true}));
        assert_eq!(
            account_status(&signed_out, None, LoginHint::Home(None), false)
                .1
                .can_logout,
            Some(false)
        );
    }

    /// Final review r3: v1 decodes `daybreak` and `features.api_key_cyber_access_programs` together
    /// (CodexProvider.ts:97-107,603-617); a mistyped one drops both.
    #[test]
    fn cyber_access_config_is_decoded_as_one_as_v1() {
        let model = model_from_codex(
            &json!({"id": "m", "model": "m", "displayName": "m", "description": "",
            "hidden": false, "isDefault": true, "defaultReasoningEffort": "medium",
            "supportedReasoningEfforts": [{"reasoningEffort": "medium", "description": ""}],
            "availableAccessPrograms": {"cyber": ["standard", "daybreakBlue"]}}),
        )
        .unwrap();
        let account = |kind: &str| -> AccountResponse {
            serde_json::from_value(json!({"account": {"type": kind, "email": null, "planType": "pro"}, "requiresOpenaiAuth": true})).unwrap()
        };
        let cyber = |account: &AccountResponse, config: Value| {
            configured_cyber_access(vec![model.clone()], account, Some(&config))
                .into_iter()
                .next()
                .and_then(|m| m.capabilities?.option_descriptors)
                .and_then(|d| {
                    d.into_iter().find_map(|d| match d {
                        ProviderOptionDescriptor::Select {
                            id, current_value, ..
                        } if id == "cyberAccessProgram" => Some(current_value),
                        _ => None,
                    })
                })
        };
        // Daybreak off with the config read keeps the model's own default (v1).
        let standard = || Some(Some("standard".to_string()));
        let chatgpt = account("chatgpt");
        assert_eq!(
            cyber(&chatgpt, json!({"daybreak": true})),
            Some(Some("daybreakBlue".to_string()))
        );
        // A mistyped feature flag next to it: v1's decode fails, daybreak counts as off.
        assert_eq!(
            cyber(
                &chatgpt,
                json!({"daybreak": true, "features": {"api_key_cyber_access_programs": "no"}})
            ),
            standard()
        );
        assert_eq!(cyber(&chatgpt, json!({"daybreak": "yes"})), standard());
        assert_eq!(
            cyber(&chatgpt, json!({"daybreak": null, "features": null})),
            standard()
        );
        // An API key with the programs turned off hides the option; a mistyped flag does not.
        let api_key = account("apiKey");
        assert_eq!(
            cyber(
                &api_key,
                json!({"features": {"api_key_cyber_access_programs": false}})
            ),
            None
        );
        assert_eq!(
            cyber(
                &api_key,
                json!({"features": {"api_key_cyber_access_programs": 0}})
            ),
            standard()
        );
        assert_eq!(cyber(&api_key, json!({"features": []})), standard());
        // Final review r4: a positional features array is not the features object.
        assert_eq!(cyber(&api_key, json!({"features": [false]})), standard());
        assert_eq!(
            cyber(&chatgpt, json!({"daybreak": true, "features": [false]})),
            standard()
        );
        assert_eq!(cyber(&chatgpt, json!([true, null])), standard());
    }

    #[test]
    fn config_answers_follow_the_pinned_schema() {
        let origins =
            json!({"model": {"name": {"type": "user", "file": "/x/config.toml"}, "version": "v1"}});
        let read = |v: Value| read_config(v);
        assert_eq!(
            read(
                json!({"config": {"model_provider": "azure", "service_tier": null, "approval_policy": 5}, "origins": origins})
            ),
            Some(json!({"model_provider": "azure", "service_tier": null, "approval_policy": 5}))
        );
        assert!(read(json!({"config": {}, "origins": {}, "layers": null})).is_some());
        for bad in [
            json!({"config": {"model_provider": "azure"}}),
            json!({"origins": {}}),
            json!({"config": [null, null], "origins": {}}),
            json!({"config": {}, "origins": []}),
            json!({"config": {"model_provider": 3}, "origins": {}}),
            json!({"config": {"service_tier": true}, "origins": {}}),
            json!({"config": {}, "origins": {"model": {"version": "v1"}}}),
            json!({"config": {}, "origins": {"model": {"name": {}, "version": 1}}}),
            // Final review r4: each origin's source is a pinned ConfigLayerSource object.
            json!({"config": {}, "origins": {"model": {"name": null, "version": "v1"}}}),
            json!({"config": {}, "origins": {"model": {"name": 7, "version": "v1"}}}),
            json!({"config": {}, "origins": {"model": {"name": {"type": "user"}, "version": "v1"}}}),
            json!({"config": {}, "origins": {"model": {"name": {"type": "nope"}, "version": "v1"}}}),
            json!({"config": {}, "origins": {"model": {"name": ["sessionFlags"], "version": "v1"}}}),
            json!({"config": {}, "origins": {"model": [{"type": "sessionFlags"}, "v1"]}}),
            json!({"config": {}, "origins": {"model": {"name": {"type": "project", "dot_codex_folder": "/p"}, "version": "v1"}}}),
            json!({"config": {}, "origins": {"model": {"name": {"type": "mdm", "domain": "d"}, "version": "v1"}}}),
            json!({"config": ["azure", null], "origins": {}}),
        ] {
            assert_eq!(read(bad.clone()), None, "{bad}");
        }
        for source in [
            json!({"type": "packagedDefaults", "file": "/a"}),
            json!({"type": "mdm", "domain": "d", "key": "k"}),
            json!({"type": "system", "file": "/a"}),
            json!({"type": "enterpriseManaged", "id": "i", "name": "n"}),
            json!({"type": "user", "file": "/a", "profile": null}),
            json!({"type": "project", "dotCodexFolder": "/p/.codex"}),
            json!({"type": "sessionFlags"}),
            json!({"type": "legacyManagedConfigTomlFromFile", "file": "/a"}),
            json!({"type": "legacyManagedConfigTomlFromMdm"}),
        ] {
            assert!(
                read(json!({"config": {}, "origins": {"k": {"name": source, "version": "v"}}}))
                    .is_some(),
                "{source}"
            );
        }
    }

    #[test]
    fn urls_follow_whatwg_origins() {
        // Every expected value below was checked against Node's `new URL` (v1's parser).
        let o = |text: &str| parse_url(text).map(|u| origin(&u));
        assert_eq!(
            o("HTTPS://API.Example.com:443/v1/").as_deref(),
            Some("https://api.example.com")
        );
        assert_eq!(
            o("http://127.0.0.1:80").as_deref(),
            Some("http://127.0.0.1")
        );
        assert_eq!(
            o("http://[::1]:8080/x").as_deref(),
            Some("http://[::1]:8080")
        );
        for invalid in [
            "http://host:99999",
            "http://:80",
            "not a url",
            "http://[::1]x",
            "http://[::::]/",
            "http://[1:2:3]/",
            "http://1.2.3.256/",
            "http://1.2.3.4.5/",
            "http://a%2fb/",
            "http://a%zz/",
        ] {
            assert_eq!(o(invalid), None, "{invalid}");
        }
        assert_eq!(parse_url("https://u:p@h/").unwrap().username(), "u");
        // Percent-encoded and dotted OpenAI hosts are still OpenAI.
        assert_eq!(
            o("https://%61pi.openai.com/v1").as_deref(),
            Some("https://api.openai.com")
        );
        assert!(!routes_away_from_openai(Some(
            "https://%61pi.openai.com/v1"
        )));
        assert!(!routes_away_from_openai(Some("https://API.OPENAI.COM./v1")));
        assert_eq!(
            o("http://[0:0:0:0:0:0:0:1]:443/").as_deref(),
            Some("http://[::1]:443")
        );
        assert_eq!(hostname(&parse_url("http://[::1]/").unwrap()), "[::1]");
        // IPv4 number forms.
        assert_eq!(o("http://0x7f.1/").as_deref(), Some("http://127.0.0.1"));
        assert_eq!(
            o("http://017700000001/").as_deref(),
            Some("http://127.0.0.1")
        );
        assert_eq!(
            o("http://2130706433:8080/").as_deref(),
            Some("http://127.0.0.1:8080")
        );
        // UTS46/IDNA: an internationalized host is punycode and away from OpenAI; fullwidth and
        // other mapped spellings of an OpenAI host are OpenAI.
        assert_eq!(
            o("https://bücher.example/v1").as_deref(),
            Some("https://xn--bcher-kva.example")
        );
        assert!(routes_away_from_openai(Some("https://bücher.example/v1")));
        assert_eq!(
            o("https://ａpi.openai.com/v1").as_deref(),
            Some("https://api.openai.com")
        );
        assert!(!routes_away_from_openai(Some("https://ａpi.openai.com/v1")));
        assert!(!routes_away_from_openai(Some(
            "https://ＡＰＩ．ＯＰＥＮＡＩ．ＣＯＭ/v1"
        )));
        assert!(!routes_away_from_openai(Some("https://chatgpt。com/x")));
        assert_eq!(
            o("https://xn--bcher-kva.example/").as_deref(),
            Some("https://xn--bcher-kva.example")
        );
        assert_eq!(
            codex_endpoint(None, Some("https://bücher.example/v1")).as_deref(),
            Some("https://xn--bcher-kva.example")
        );
        // Effective base URL is `url.toString()` without trailing slashes, as v1.
        assert_eq!(
            read_effective_base_url(
                &json!({"openai_base_url": "https://bücher.example/v1/"}),
                None
            )
            .as_deref(),
            Some("https://xn--bcher-kva.example/v1")
        );
        assert_eq!(
            read_effective_base_url(&json!({"openai_base_url": "https://h/v1?"}), None).as_deref(),
            Some("https://h/v1?")
        );
        assert_eq!(
            read_effective_base_url(&json!({"openai_base_url": "https://u@h/v1"}), None),
            None
        );
        assert_eq!(
            read_effective_base_url(&json!({"openai_base_url": "https://h/v1#x"}), None),
            None
        );
    }

    #[test]
    fn effective_base_url_follows_v1() {
        assert_eq!(
            read_effective_base_url(&json!({}), None).as_deref(),
            Some("https://api.openai.com/v1")
        );
        assert_eq!(
            read_effective_base_url(
                &json!({"openai_base_url": "http://127.0.0.1:9999/v1/"}),
                None
            )
            .as_deref(),
            Some("http://127.0.0.1:9999/v1")
        );
        // An OPENAI_BASE_URL the config does not match makes the route unobservable.
        assert_eq!(
            read_effective_base_url(&json!({}), Some("http://x/v1")),
            None
        );
        assert_eq!(
            read_effective_base_url(&json!({"model_provider": "azure", "model_providers": {"azure": {"base_url": "https://a.example.com/o"}}}), None).as_deref(),
            Some("https://a.example.com/o")
        );
        assert_eq!(
            read_effective_base_url(&json!({"openai_base_url": "https://h/v1?k=1"}), None),
            None
        );
        assert!(!routes_away_from_openai(Some("https://api.openai.com/v1")));
        assert!(!routes_away_from_openai(Some("https://eu.chatgpt.com/x")));
        assert!(routes_away_from_openai(Some("http://127.0.0.1:9999/v1")));
        assert!(!routes_away_from_openai(None));
        assert_eq!(
            codex_endpoint(None, Some("http://127.0.0.1:9999/v1")).as_deref(),
            Some("http://127.0.0.1:9999")
        );
        assert_eq!(
            codex_endpoint(None, Some("https://api.openai.com/v1")),
            None
        );
    }

    #[test]
    fn timestamps_are_validated() {
        for bad in [
            "2026-02-30T00:00:00Z",
            "2026-11-28T25:00:00Z",
            "2026-11-28T13:26:11Zjunk",
            "2026-11-28T13:26:11+0900",
            "2026-11-28T13:26:11+24:00",
            "2026-11-28T13:26:11.Z",
            "2026-13-01T00:00:00Z",
        ] {
            assert_eq!(parse_rfc3339_ms(bad), None, "{bad}");
        }
        assert!(parse_rfc3339_ms("2024-02-29T00:00:00Z").is_some());
    }

    #[test]
    fn model_names_never_split_a_character() {
        assert_eq!(format_model_name("éé-x"), "éé-X");
        assert_eq!(format_model_name("Gé"), "Gé");
        assert_eq!(format_model_name("GPT"), "GPT");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cli_version_caps_stdout_at_64kib() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("goat2-codex-ver-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let late_script = dir.join("late-version");
        std::fs::write(
            &late_script,
            r#"#!/usr/bin/env python3
import signal, sys
signal.signal(signal.SIGPIPE, signal.SIG_IGN)
try:
    sys.stdout.write(("x" * (96 * 1024)) + "\ncodex-cli 0.167.0\n")
    sys.stdout.flush()
except BrokenPipeError:
    pass
"#,
        )
        .unwrap();
        std::fs::set_permissions(&late_script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let early_script = dir.join("early-version");
        std::fs::write(
            &early_script,
            r#"#!/usr/bin/env python3
import signal, sys
signal.signal(signal.SIGPIPE, signal.SIG_IGN)
try:
    sys.stdout.write("codex-cli 0.167.0\n" + ("x" * (96 * 1024)))
    sys.stdout.flush()
except BrokenPipeError:
    pass
"#,
        )
        .unwrap();
        std::fs::set_permissions(&early_script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let opts = CodexEngineOptions::default();
        let late = cli_version(&opts, &late_script, &dir, None).await;
        let early = cli_version(&opts, &early_script, &dir, None).await;
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(
            late,
            Ok(None),
            "version past 64 KiB cap must not be read into memory"
        );
        assert_eq!(early, Ok(Some("0.167.0".to_string())));
    }

    #[test]
    fn session_usage_route_keeps_the_sign_ins_limits_only_on_openai() {
        let route = |config: Value, env: Option<&str>| {
            session_usage_route(json!({"config": config, "origins": {}}), env)
        };
        let routed = |s: &str| Some(UsageRoute::Routed(s.to_owned()));
        assert_eq!(route(json!({}), None), Some(UsageRoute::Native));
        assert_eq!(
            route(
                json!({"openai_base_url": "https://chatgpt.com/backend-api/codex"}),
                None
            ),
            Some(UsageRoute::Native)
        );
        // OpenCodex on the owner's Mac; credentials and the path never reach the name.
        assert_eq!(
            route(
                json!({"openai_base_url": "http://127.0.0.1:10100/v1"}),
                None
            ),
            routed("http://127.0.0.1:10100")
        );
        assert_eq!(
            route(
                json!({"model_provider": "gw", "model_providers": {"gw": {"base_url": "https://gw.example/v1"}}}),
                None
            ),
            routed("https://gw.example")
        );
        assert_eq!(
            route(json!({"model_provider": "gw"}), None),
            routed("a custom model provider")
        );
        // The env applies only where the config leaves the built-in provider on its default.
        assert_eq!(
            route(json!({}), Some("http://u:p@127.0.0.1:10100/v1?k=v")),
            routed("http://127.0.0.1:10100")
        );
        assert_eq!(
            route(
                json!({"openai_base_url": "https://api.openai.com/v1"}),
                Some("http://127.0.0.1:10100/v1")
            ),
            Some(UsageRoute::Native)
        );
        assert_eq!(
            route(json!({}), Some("https://api.openai.com/v1")),
            Some(UsageRoute::Native)
        );
        // Like routes_to_native_openai: plain HTTP or another OpenAI host is not Codex's service.
        assert_eq!(
            route(json!({}), Some("http://api.openai.com/v1")),
            routed("http://api.openai.com")
        );
        assert_eq!(
            route(json!({}), Some("https://proxy.openai.com/v1")),
            routed("https://proxy.openai.com")
        );
        assert_eq!(route(json!({}), Some(" ")), Some(UsageRoute::Native));
        // Unreadable answers decide nothing.
        assert_eq!(session_usage_route(json!({"config": {}}), None), None);
        assert_eq!(session_usage_route(json!([]), None), None);
    }
}
