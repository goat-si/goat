use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use super::{Agent, MCP_SERVERS, antigravity_fx, env, flag, prompt};

/// `GOAT_ACP_URL_ELICITATION_ONCE_PATH`: the first `session/new` asks for the sign-in, later ones do not.
fn sign_in_pending() -> bool {
    match env("GOAT_ACP_URL_ELICITATION_ONCE_PATH") {
        None => true,
        Some(path) if std::path::Path::new(&path).exists() => false,
        Some(path) => std::fs::write(path, "asked").is_ok(),
    }
}

/// Signed in by `authenticate` on this process, a saved sign-in, or the env_var method's key.
fn signed_in(agent: &Agent) -> bool {
    agent.authenticated.load(Ordering::SeqCst)
        || env("GOAT_ACP_AUTH_STATE_PATH").is_some_and(|p| std::path::Path::new(&p).exists())
        || env("GOAT_ACP_AUTH_ENV_VAR")
            .is_some_and(|name| env(&name).is_some_and(|v| !v.is_empty()))
}

pub(crate) fn handle_request(agent: Arc<Agent>, id: Value, method: String, params: Value) {
    if matches!(
        method.as_str(),
        "session/new" | "session/load" | "session/resume"
    ) {
        *MCP_SERVERS.lock().unwrap() = params.get("mcpServers").cloned();
    }
    if let Some(once_path) = env("GOAT_ACP_TRANSIENT_INIT_FAIL_ONCE_PATH")
        && method == "initialize"
        && !std::path::Path::new(&once_path).exists()
    {
        let _ = std::fs::write(&once_path, "failed-once");
        agent.error(
            &id,
            -32603,
            "transient stale process lock during initialize",
        );
        return;
    }
    if let Some(message) = env("GOAT_ACP_REFUSE_V2")
        && method == "initialize"
        && params["protocolVersion"].as_u64() > Some(1)
    {
        agent.error(&id, -32602, &message);
        return;
    }
    if env("GOAT_ACP_FAIL_ECHOING").as_deref() == Some(method.as_str()) {
        let name = env("GOAT_ACP_FAIL_ECHO_VAR").unwrap_or_else(|| "OPENAI_BASE_URL".into());
        let mut base_url = env(&name).unwrap_or_default();
        if flag("GOAT_ACP_FAIL_ECHO_ENCODED") {
            base_url = base_url
                .bytes()
                .map(|b| {
                    if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                        (b as char).to_string()
                    } else {
                        format!("%{b:02X}")
                    }
                })
                .collect();
        }
        agent.write(json!({"jsonrpc": "2.0", "id": id, "error": {
            "code": -32603, "message": "Internal error",
            "data": {"details": format!("bad baseUrl {base_url}")}
        }}));
        return;
    }
    if antigravity_fx::handle_request(&agent, &id, &method, &params) {
        return;
    }
    match method.as_str() {
        "initialize" => handle_initialize(&agent, &id, &params),
        "authenticate" => handle_authenticate(&agent, &id, &params),
        "logout" => {
            agent.authenticated.store(false, Ordering::SeqCst);
            if let Some(path) = env("GOAT_ACP_AUTH_STATE_PATH") {
                let _ = std::fs::remove_file(path);
            }
            agent.respond(&id, json!({}));
        }
        "session/new" if flag("GOAT_ACP_URL_ELICITATION_ON_NEW") && sign_in_pending() => {
            let agent2 = Arc::clone(&agent);
            std::thread::spawn(move || {
                let answer = agent2.request("elicitation/create", json!({"mode": "url", "elicitationId": "login-1", "message": "Sign in", "url": "https://example.invalid/login"}));
                if let Some(path) = env("GOAT_ACP_ELICITATION_RESPONSE_LOG_PATH") {
                    let _ = std::fs::write(path, answer.to_string());
                }
                agent2.error(&id, -32000, "Authentication required");
            });
        }
        "session/new" => handle_session_new(&agent, &id),
        "session/delete" if env("GOAT_ACP_SESSION_DELETE_HANG").is_some() => {
            let path = env("GOAT_ACP_SESSION_DELETE_HANG").unwrap_or_default();
            #[cfg(unix)]
            if flag("GOAT_ACP_SESSION_DELETE_CLOSE_STDOUT") {
                // SAFETY: closes this process's own stdout; nothing writes to it after this.
                unsafe { libc::close(1) };
            }
            let mut seen = std::fs::OpenOptions::new().write(true).open(path).unwrap();
            let _ = writeln!(seen, "delete");
            loop {
                std::thread::park();
            }
        }
        "session/delete" if flag("GOAT_ACP_SESSION_DELETE") => agent.respond(&id, json!({})),
        "session/list" if env("GOAT_ACP_SESSION_LIST").is_some() => {
            let count: usize = env("GOAT_ACP_SESSION_LIST")
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            let cwd = params.get("cwd").cloned().unwrap_or(Value::Null);
            let result = match params.get("cursor").and_then(Value::as_str) {
                None => json!({
                    "sessions": (0..count)
                        .map(|i| json!({"sessionId": format!("s-{i}"), "cwd": cwd, "title": format!("Session {i}")}))
                        .collect::<Vec<_>>(),
                    "nextCursor": "agent-2",
                }),
                Some("agent-2") => json!({
                    "sessions": (0..2)
                        .map(|i| json!({"sessionId": format!("t-{i}"), "cwd": cwd}))
                        .collect::<Vec<_>>(),
                }),
                Some(_) => return agent.error(&id, -32602, "bad cursor"),
            };
            agent.respond(&id, result);
        }
        "session/load" | "session/resume" => {
            let session = params
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or("mock-session-1")
                .to_owned();
            if method == "session/load" && flag("GOAT_ACP_EMIT_LOAD_REPLAY") {
                agent.user_chunk(&session, "earlier question");
                agent.update(&session, json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "replay thought"}}));
                agent.text_chunk(&session, "replay");
                agent.update(&session, json!({"sessionUpdate": "tool_call", "toolCallId": "replay-tool-1", "title": "Replay tool", "kind": "read", "status": "in_progress"}));
                agent.update(&session, json!({"sessionUpdate": "tool_call_update", "toolCallId": "replay-tool-1", "status": "completed"}));
            }
            agent.respond(
                &id,
                json!({"modes": agent.modes(), "configOptions": agent.model_options()}),
            );
        }
        "session/set_mode" => {
            if let Some(mode) = params.get("modeId").and_then(Value::as_str) {
                *agent.mode.lock().unwrap() = mode.to_owned();
            }
            agent.respond(&id, json!({}));
        }
        "session/set_config_option" => {
            if params.get("configId").and_then(Value::as_str) == Some("model")
                && let Some(value) = params.get("value").and_then(Value::as_str)
            {
                *agent.model.lock().unwrap() = value.to_owned();
            }
            if params.get("configId").and_then(Value::as_str) == Some("permission_mode")
                && let Some(value) = params.get("value").and_then(Value::as_str)
            {
                *agent.mode.lock().unwrap() = value.to_owned();
            }
            if flag("GOAT_ACP_SET_CONFIG_BARE") {
                agent.respond(&id, json!({}));
            } else {
                agent.respond(&id, json!({"configOptions": agent.model_options()}));
            }
        }
        "session/set_model" => {
            if flag("GOAT_ACP_REJECT_SET_MODEL_META") && params.get("_meta").is_some() {
                agent.error(&id, -32602, "Unsupported reasoning effort");
                return;
            }
            if let Some(value) = params.get("modelId").and_then(Value::as_str) {
                *agent.model.lock().unwrap() = value.to_owned();
            }
            agent.respond(&id, json!({}));
        }
        "_x.ai/interject" if !flag("GOAT_ACP_NO_INTERJECT") => {
            if let Some(reason) = env("GOAT_ACP_REJECT_INTERJECT") {
                agent.respond(&id, json!({"accepted": false, "reason": reason}));
            } else {
                let session = params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or("mock-session-1");
                if let Some(text) = params
                    .pointer("/prompt/0/text")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    agent.text_chunk(session, &format!("interjected: {text}"));
                }
                agent.respond(&id, json!({"accepted": true}));
            }
        }
        "session/prompt" => prompt::prompt(agent, id, params),
        _ => agent.error(&id, -32601, &format!("Method not found: {method}")),
    }
}

fn handle_initialize(agent: &Agent, id: &Value, params: &Value) {
    let mut caps = json!({
        "loadSession": env("GOAT_ACP_LOAD_SESSION").as_deref() != Some("0"),
        "promptCapabilities": {"image": true, "embeddedContext": true},
        "mcpCapabilities": {"http": flag("GOAT_ACP_MCP_HTTP"), "acp": flag("GOAT_ACP_MCP_ACP")},
        "sessionCapabilities": {}
    });
    if flag("GOAT_ACP_SYSTEM_PROMPT") {
        caps["sessionCapabilities"]["systemPrompt"] = json!({});
    }
    if flag("GOAT_ACP_RESUME_SESSION") {
        caps["sessionCapabilities"]["resume"] = json!({});
    }
    if flag("GOAT_ACP_SESSION_DELETE") {
        caps["sessionCapabilities"]["delete"] = json!({});
    }
    if env("GOAT_ACP_SESSION_LIST").is_some() {
        caps["sessionCapabilities"]["list"] = json!({});
    }
    if let Some(meta_json) = env("GOAT_ACP_CAPABILITIES_META_JSON")
        && let Ok(meta) = serde_json::from_str::<Value>(&meta_json)
    {
        caps["_meta"] = meta;
    }
    // The lower of the client's offer and the version this mock speaks
    // (`GOAT_ACP_PROTOCOL_VERSION`, default 1), as an ACP agent answers, unless
    // `GOAT_ACP_FORCE_PROTOCOL_VERSION` forces a specific answer (e.g. a v3-only agent).
    let offered = params
        .get("protocolVersion")
        .and_then(Value::as_u64)
        .unwrap_or(1);
    let supported = env("GOAT_ACP_PROTOCOL_VERSION")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(1);
    let answered = env("GOAT_ACP_FORCE_PROTOCOL_VERSION")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or_else(|| offered.min(supported));
    let mut result = json!({
        "protocolVersion": answered,
        "agentCapabilities": caps,
        "agentInfo": {
            "name": env("GOAT_ACP_AGENT_NAME").unwrap_or_else(|| "goat2-acp-mock-agent".into()),
            "version": env("GOAT_ACP_AGENT_VERSION").unwrap_or_else(|| "0.0.0".into())
        },
        "authMethods": []
    });
    if let Some(method_id) = env("GOAT_ACP_AUTH_METHOD_ID") {
        result["authMethods"] = json!([{"id": method_id, "name": "Mock agent authentication"}]);
    }
    if let Some(methods) =
        env("GOAT_ACP_AUTH_METHODS").and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
    {
        result["authMethods"] = methods;
    }
    if let Some(meta) =
        env("GOAT_ACP_INITIALIZE_META").and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
    {
        result["_meta"] = meta;
    }
    if flag("GOAT_ACP_LOGOUT") {
        result["agentCapabilities"]["auth"] = json!({"logout": {}});
    }
    agent.respond(id, result);
}

fn handle_authenticate(agent: &Agent, id: &Value, params: &Value) {
    let wanted = env("GOAT_ACP_AUTH_METHOD_ID");
    let got = params
        .get("methodId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if let Some(lines) = env("GOAT_ACP_AUTH_STDERR") {
        eprintln!("{lines}");
    }
    if let Some(fifo) = env("GOAT_ACP_AUTH_HOLD_FIFO") {
        let _ = std::fs::read(fifo);
    }
    let missing = env("GOAT_ACP_AUTH_NEEDS_ENV").filter(|name| env(name).is_none());
    if wanted.as_deref().is_some_and(|w| w != got) {
        agent.error(
            id,
            -32602,
            &format!("Unknown mock authentication method: {got}"),
        );
    } else if let Some(name) = missing {
        let base_url = env("OPENAI_BASE_URL").unwrap_or_else(|| "(default)".into());
        agent.write(json!({"jsonrpc": "2.0", "id": id, "error": {
            "code": -32603,
            "message": "Internal error",
            "data": {"details": format!("Missing API key for openai auth. Current model: 'coder-model', baseUrl: '{base_url}'. Provide an API key via settings (security.auth.apiKey), or set the environment variable '{name}'.")}
        }}));
    } else {
        agent.authenticated.store(true, Ordering::SeqCst);
        if let Some(path) = env("GOAT_ACP_AUTH_STATE_PATH") {
            let _ = std::fs::write(path, "signed in");
        }
        agent.respond(id, json!({}));
    }
}

fn handle_session_new(agent: &Agent, id: &Value) {
    if (env("GOAT_ACP_AUTH_METHOD_ID").is_some() || flag("GOAT_ACP_AUTH_REQUIRED"))
        && !signed_in(agent)
    {
        agent.error(id, -32000, "Authentication required");
        return;
    }
    let session_id = env("GOAT_ACP_SESSION_ID").unwrap_or_else(|| "mock-session-1".into());
    let mut result = json!({
        "sessionId": session_id,
        "modes": agent.modes(),
        "configOptions": if flag("GOAT_ACP_LATE_MODELS") { json!([]) } else { agent.model_options() }
    });
    if let Some(models) =
        env("GOAT_ACP_SESSION_MODELS").and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
    {
        result["models"] = models;
    }
    if flag("GOAT_ACP_GROK_MODELS") {
        // v1 acp-mock-agent.ts:431-461 (grokAcpModels / modelState).
        let model = env("GOAT_ACP_GROK_MODEL").unwrap_or_else(|| "grok-4.6".into());
        let context: u64 = env("GOAT_ACP_GROK_CONTEXT_TOKENS")
            .and_then(|v| v.parse().ok())
            .unwrap_or(500_000);
        let effort = env("GOAT_ACP_INITIAL_GROK_REASONING_EFFORT").unwrap_or_else(|| "high".into());
        // v1 modelState (acp-mock-agent.ts:451-461) keeps a chosen Grok model current
        // (round 7 part 8b.3).
        let chosen = agent.model.lock().unwrap().clone();
        let current = if chosen == model || chosen == "grok-mock-alt" {
            chosen
        } else {
            model.clone()
        };
        result["models"] = json!({"currentModelId": current, "availableModels": [
            {"modelId": model, "name": "Grok 4.6", "_meta": {
                "totalContextTokens": context, "contextWindows": [256000, 500000],
                "supportsReasoningEffort": true, "reasoningEffort": effort,
                "reasoningEfforts": [
                    {"id": "xhigh", "value": "xhigh", "label": "Extra High Effort", "default": false},
                    {"id": "high", "value": "high", "label": "High Effort", "default": true},
                    {"id": "low", "value": "low", "label": "Low Effort", "default": false}
                ]}},
            {"modelId": "grok-mock-alt", "name": "Grok Mock Alt"}
        ]});
    }
    agent.respond(id, result);
    if flag("GOAT_ACP_LATE_MODELS") {
        agent.update(
            "mock-session-1",
            json!({"sessionUpdate": "config_option_update", "configOptions": agent.model_options()}),
        );
    }
    if flag("GOAT_ACP_EMIT_COMMANDS") {
        agent.update(
            "mock-session-1",
            json!({"sessionUpdate": "available_commands_update", "availableCommands": [{"name": "review", "description": "Review the diff"}]}),
        );
    }
}
