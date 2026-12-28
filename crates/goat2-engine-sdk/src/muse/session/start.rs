//! Session start and resume (index.ts `start()`, adapter.ts:1756-1813 in v1).

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{EngineDriver, EngineRef, RuntimeMode};
use goat2_engine_api::agent_memory_limit::MemoryLimit;
use goat2_engine_api::{
    EngineError, EngineHandle, ExternalMcpTransport, Instructions, SessionSpec,
};
use serde_json::{Map, Value, json};
use tokio::sync::{Notify, mpsc, watch};

use super::mode::{approval_mode, safe_mode};
use super::relay::Relay;
use super::scrub::Scrubber;
use super::state::State;
use super::stream::DeltaStage;
use super::{Config, Inner, MuseSession};
use crate::attachments::AttachmentResolver;
use crate::event_redaction::{EngineEventRedactor, EngineRedaction};
use crate::muse::launch::{
    MuseHost, MuseLaunch, SESSION_INITIALIZE_TIMEOUT, ServeMode, spawn_and_initialize,
};
use crate::muse::probe::resolve_provider;
use crate::muse::wire::{CommandOptions, MspInbound, mint_command_id};
use crate::translator::Translator;
use crate::workspace_trust::WorkspaceTrust;

/// index.ts `start`: `session/start`, `session/resume` and `session/setApprovalMode` are bounded at 30 s.
const START_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// The helper's start failure (HelperError `start_failed`).
const START_FAILED: &str = "Muse could not start or resume the session";

/// The message the helper's `auth_required` carries; the Rust helper glue puts it in front of the start
/// failure (helper/auth.rs `reported_sign_in`).
const SIGN_IN: &str = "Muse requires sign-in";

/// redact.ts `MIN_REDACTABLE_SECRET_LEN`.
const MIN_SECRET_LEN: usize = 8;

/// index.ts `composePreamble`: Muse has no system-prompt slot, so the instructions ride the first prompt;
/// after a resume only `appendSystemPrompt` does (the first-message preamble belongs to new sessions).
pub(super) fn compose_preamble(instructions: Option<&Instructions>, resumed: bool) -> String {
    let Some(instructions) = instructions else {
        return String::new();
    };
    let mut parts = vec![instructions.append_system_prompt.as_deref()];
    if !resumed {
        parts.push(instructions.first_message_preamble.as_deref());
    }
    parts
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// index.ts `museMcpServers`: external servers (never one named "goat"), then GOAT's own last so it wins.
pub(super) fn mcp_servers(spec: &SessionSpec) -> Value {
    let mut servers = Map::new();
    for server in spec
        .external_mcp_servers
        .iter()
        .filter(|server| !server.is_reserved_goat_name())
    {
        if server.provider_name.to_lowercase() == "goat" {
            continue;
        }
        let config = match &server.transport {
            ExternalMcpTransport::Stdio { command, args, env } => json!({
                "transport": "stdio",
                "mode": "optional",
                "command": command,
                "args": args,
                "env": env,
            }),
            ExternalMcpTransport::Http { url, headers } => json!({
                "transport": "streamableHttp",
                "mode": "optional",
                "url": url,
                "headers": headers,
            }),
        };
        servers.insert(server.provider_name.clone(), config);
    }
    servers.insert(
        "goat".into(),
        json!({
            "transport": "streamableHttp",
            "mode": "optional",
            "url": spec.mcp.url,
            "headers": { "Authorization": format!("Bearer {}", spec.mcp.bearer_token) },
        }),
    );
    Value::Object(servers)
}

/// redact.ts `ENV_SECRET_NAME`: /(?:token|secret|password|api[_-]?key|credential|authorization)/i.
fn secret_name(key: &str) -> bool {
    let lower = key.to_lowercase();
    [
        "token",
        "secret",
        "password",
        "credential",
        "authorization",
        "apikey",
        "api_key",
        "api-key",
    ]
    .iter()
    .any(|word| lower.contains(word))
}

/// The engine helper's redactor also held every secret-named variable of its environment and of the
/// instance's launch env (redact.ts `collectOrderedSecrets`); the native driver keeps that coverage.
pub(in crate::muse) fn environment_secrets(launch: &MuseLaunch) -> Vec<String> {
    std::env::vars()
        .chain(launch.env.iter().cloned())
        .filter(|(key, value)| {
            secret_name(key) && value.trim().encode_utf16().count() >= MIN_SECRET_LEN
        })
        .map(|(_, value)| value)
        .collect()
}

/// redact.ts `BEARER_HEADER_VALUE` (/^Bearer\s+(\S+)$/i on the trimmed value): a header's token on its own, when
/// it is at least `MIN_REDACTABLE_SECRET_LEN` long.
fn bearer_header_token(value: &str) -> Option<&str> {
    let value = value.trim();
    let head = value.get(..6)?;
    if !head.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let rest = &value[6..];
    let token = rest.trim_start_matches(char::is_whitespace);
    let token_ok = token.len() < rest.len()
        && !token.is_empty()
        && !token.contains(char::is_whitespace)
        && token.encode_utf16().count() >= MIN_SECRET_LEN;
    token_ok.then_some(token)
}

/// redact.ts `collectOrderedSecrets`: the secrets whose length sets the streaming stage's inline threshold.
fn stage_secrets(spec: &SessionSpec, mut secrets: Vec<String>) -> Vec<String> {
    if !spec.mcp.bearer_token.trim().is_empty() {
        secrets.push(spec.mcp.bearer_token.clone());
    }
    for server in &spec.external_mcp_servers {
        for value in server.redactable_secret_values() {
            secrets.push(value.to_string());
            if let Some(token) = bearer_header_token(value) {
                secrets.push(token.to_string());
            }
        }
    }
    if let Some(password) = spec
        .instance
        .as_ref()
        .and_then(|t| t.server_password.clone())
    {
        secrets.push(password);
    }
    secrets
}

/// The thread's folder and its additional ones, each once (MSP `workspaceRoots`: the first is the cwd).
fn workspace_roots(engine: &goat2_contracts::EngineConfig) -> Vec<String> {
    let mut roots = vec![engine.cwd.clone()];
    for root in engine.additional_workspace_roots.iter().flatten() {
        // As paths: a trailing slash names the same folder.
        let known = |known: &String| std::path::Path::new(known) == std::path::Path::new(root);
        if !root.trim().is_empty() && !roots.iter().any(known) {
            roots.push(root.clone());
        }
    }
    roots
}

/// Start (or resume) one Muse thread session. The caller checked the send gate before this.
pub(crate) async fn start_session(
    spec: SessionSpec,
    gate: Option<Arc<dyn goat2_engine_api::SendGate>>,
    attachments: Option<AttachmentResolver>,
    workspace_trust: Option<WorkspaceTrust>,
) -> Result<EngineHandle, EngineError> {
    let resume = spec
        .resume
        .as_ref()
        .filter(|reference| reference.driver == EngineDriver::Muse)
        .map(|reference| reference.id.clone());
    let runtime_mode = safe_mode(&spec.engine.runtime_mode);
    let full_access = runtime_mode == RuntimeMode::FullAccess;
    let launch = MuseLaunch::for_session(spec.launch(), &spec.skills)
        .with_cwd(Some(std::path::PathBuf::from(&spec.engine.cwd)));
    let host = spawn_and_initialize(
        &launch,
        ServeMode::Session { full_access },
        MemoryLimit::Own,
        SESSION_INITIALIZE_TIMEOUT,
    )
    .await
    .map_err(|error| match error.startup_cause() {
        Some(cause) => EngineError::StartFailed(format!("{START_FAILED}: {cause}")),
        None => start_failed(error.looks_like_auth()),
    })?;
    let provider_id = resolve_provider(&host.client, &launch).await;
    let id = resume.clone().unwrap_or_else(mint_command_id);
    let opening = Opening {
        id: &id,
        resume: resume.is_some(),
        runtime_mode: &runtime_mode,
        provider_id: &provider_id,
    };
    let (mut host, model) = match open_session(&host, &spec, opening).await {
        Ok(model) => (host, model),
        Err(auth) => {
            host.close().await;
            return Err(start_failed(auth));
        }
    };
    // The SDK drops notifications that arrive before the session registers its handler (index.ts sets it
    // up after session/start); keep only what ends or breaks the connection.
    let mut early = Vec::new();
    while let Ok(message) = host.inbound.try_recv() {
        if !matches!(message, MspInbound::Notification { .. }) {
            early.push(message);
        }
    }
    let instance_id = spec
        .instance
        .as_ref()
        .map(|target| target.instance_id.clone())
        .unwrap_or_else(|| spec.engine.provider_instance_id.clone());
    let secrets = stage_secrets(&spec, environment_secrets(&launch));
    let redaction = Arc::new(EngineRedaction::from_spec_with(&spec, &secrets));
    let stage = DeltaStage::new(&secrets);
    let translator = Translator::new(
        spec.thread_id.clone(),
        instance_id.clone(),
        id.clone(),
        EngineEventRedactor::new(Arc::clone(&redaction)),
    );
    let (raw_tx, raw_rx) = mpsc::unbounded_channel();
    let (events_tx, events) = mpsc::unbounded_channel();
    let (translated_tx, translated) = mpsc::unbounded_channel();
    tokio::spawn(translator.run(raw_rx, translated_tx));
    let relay = Arc::new(Relay::new(spec.thread_id.clone(), id.clone(), redaction));
    tokio::spawn(Arc::clone(&relay).run(translated, events_tx));
    let model_instance_id = spec.engine.model_selection.instance_id.as_str().to_string();
    let usage_instance_id = Some(instance_id.as_str().trim())
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| model_instance_id.clone());
    let state = State::new(
        runtime_mode,
        model.unwrap_or_else(|| spec.engine.model_selection.model.clone()),
        compose_preamble(spec.instructions.as_ref(), resume.is_some()),
    );
    let MuseHost {
        client,
        inbound,
        process,
        cli,
        ..
    } = host;
    let pgid = process.pid();
    let inner = Arc::new(Inner {
        client,
        engine_ref: id.clone(),
        config: Config {
            thread_id: spec.thread_id.clone(),
            usage_instance_id,
            model_instance_id,
            full_access,
            workspace_roots: workspace_roots(&spec.engine),
            provider_id,
            resumed: resume.is_some(),
            provider_instance_id: instance_id,
            provider_catalog_epoch: spec.provider_catalog_epoch,
            workspace_trust,
        },
        state: Mutex::new(state),
        events: raw_tx,
        stream: Mutex::new(stage),
        start_cancel: Mutex::new(Arc::new(crate::jsonl::WriteCancel::new())),
        scrubber: Scrubber::new(secrets),
        relay,
        exited: AtomicBool::new(false),
        forced: watch::Sender::new(false),
        stopped: watch::Sender::new(false),
        cli,
        config_lock: tokio::sync::Mutex::new(()),
        item_changed: Notify::new(),
        process: tokio::sync::Mutex::new(Some(process)),
        pgid,
        gate,
        attachments,
    });
    let (feed_tx, feed_rx) = mpsc::unbounded_channel();
    for message in early {
        let _ = feed_tx.send(message);
    }
    tokio::spawn(forward(inbound, feed_tx));
    tokio::spawn(Arc::clone(&inner).pump(feed_rx));
    Ok(EngineHandle {
        session: Box::new(MuseSession { inner }),
        events,
        engine_ref: EngineRef {
            driver: EngineDriver::Muse,
            id,
        },
    })
}

/// Hands the host's remaining inbound on after the early messages kept at start.
async fn forward(
    mut from: mpsc::UnboundedReceiver<MspInbound>,
    to: mpsc::UnboundedSender<MspInbound>,
) {
    while let Some(message) = from.recv().await {
        if to.send(message).is_err() {
            return;
        }
    }
}

fn start_failed(auth: bool) -> EngineError {
    if auth {
        EngineError::StartFailed(format!("{SIGN_IN}: {START_FAILED}"))
    } else {
        EngineError::StartFailed(START_FAILED.to_string())
    }
}

struct Opening<'a> {
    id: &'a str,
    resume: bool,
    runtime_mode: &'a RuntimeMode,
    provider_id: &'a str,
}

/// `session/start` or `session/resume` (+ `session/setApprovalMode`). Err(true) when the failure looked
/// like a sign-in problem. Ok: the model a resumed session runs, when Muse says (blank: it has none on record).
async fn open_session(
    host: &MuseHost,
    spec: &SessionSpec,
    opening: Opening<'_>,
) -> Result<Option<String>, bool> {
    let Opening {
        id,
        resume,
        runtime_mode,
        provider_id,
    } = opening;
    // GOAT's MCP endpoint is always configured, so the host must grant per-session MCP.
    if !host.granted("sessionMcp") {
        return Err(false);
    }
    let config = json!({ "mcpServers": mcp_servers(spec) });
    let profile = if *runtime_mode == RuntimeMode::FullAccess {
        ":unrestricted"
    } else {
        ":ask-me"
    };
    let mode = approval_mode(runtime_mode);
    let mut params = Map::new();
    params.insert("sessionId".into(), json!(id));
    let method = if resume {
        params.insert("excludeItems".into(), json!(true));
        params.insert("config".into(), config);
        params.insert("permissionProfile".into(), json!(profile));
        "session/resume"
    } else {
        params.insert("workspaceRoot".into(), json!(spec.engine.cwd));
        params.insert("config".into(), config);
        params.insert("modelId".into(), json!(spec.engine.model_selection.model));
        params.insert("providerId".into(), json!(provider_id));
        params.insert("approvalMode".into(), json!(mode));
        params.insert("permissionProfile".into(), json!(profile));
        "session/start"
    };
    let result = host
        .client
        .command(method, params, CommandOptions::once(START_COMMAND_TIMEOUT))
        .await
        .map_err(|error| error.looks_like_auth())?;
    let session_ok = result
        .get("session")
        .and_then(|s| s.get("sessionId"))
        .and_then(Value::as_str)
        == Some(id);
    let projection_lost = result
        .get("history")
        .and_then(|h| h.get("noneReason"))
        .and_then(Value::as_str)
        == Some("projectionUnavailable");
    if !session_ok || projection_lost {
        return Err(false);
    }
    if resume {
        let mut params = Map::new();
        params.insert("sessionId".into(), json!(id));
        params.insert("mode".into(), json!(mode));
        host.client
            .command(
                "session/setApprovalMode",
                params,
                CommandOptions::once(START_COMMAND_TIMEOUT),
            )
            .await
            .map_err(|error| error.looks_like_auth())?;
    }
    let model = result.pointer("/session/modelId").filter(|_| resume);
    Ok(model.map(|model| model.as_str().unwrap_or_default().to_string()))
}

#[cfg(test)]
mod tests {
    use super::bearer_header_token;

    #[test]
    fn secret_lengths_are_counted_in_utf16_units_like_the_helper() {
        let launch = super::MuseLaunch {
            env: vec![
                ("MUSE_TOKEN".into(), "🔑🔑🔑🔑".into()),
                ("OTHER_TOKEN".into(), "abc".into()),
            ],
            ..Default::default()
        };
        let secrets = super::environment_secrets(&launch);
        assert!(secrets.contains(&"🔑🔑🔑🔑".to_string()));
        assert!(!secrets.contains(&"abc".to_string()));
    }

    #[test]
    fn bearer_header_tokens_follow_the_helper_pattern() {
        assert_eq!(bearer_header_token("Bearer abcdefgh"), Some("abcdefgh"));
        assert_eq!(
            bearer_header_token(" bearer	abcdefghij "),
            Some("abcdefghij")
        );
        assert_eq!(bearer_header_token("Bearer short"), None);
        assert_eq!(bearer_header_token("Bearer two words!"), None);
        assert_eq!(bearer_header_token("Bearerabcdefgh"), None);
        assert_eq!(bearer_header_token("Basic abcdefghij"), None);
    }
}
