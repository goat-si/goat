//! Antigravity and fx profiles of the fake ACP agent.
//!
//! Antigravity from v1 `apps/server/scripts/acp-mock-agent.ts` (`GOAT_ACP_ANTIGRAVITY`, :45,
//! :158-224, :392-401, :537-557, :628-652, :820-844), `acpMockAntigravityThoughtLevel.ts` and
//! `acpMockHarnessFailure.ts` at 916b5ccc1b2; fx (GOAT 2) from what `provider-fx/src/server/acpSupport.ts`
//! says fx 0.0.13 does: `ask`/`code` modes reported as `ask`, `model` and `effort` options.
//!
//! - `GOAT_ACP_ANTIGRAVITY=1`: the Antigravity profile: its four auth methods (`authenticate` takes
//!   `oauth-personal`, or `gemini-api-key` with `GEMINI_API_KEY` set), models
//!   `gemini-test-low`/`gemini-test-high`, a `mode` option `default`/`auto_edit`/`yolo`
//!   (`GOAT_ACP_INITIAL_MODE`), `agentInfo.version` from `GOAT_ACP_AGENT_VERSION` (default 1.5.1).
//! - `GOAT_ACP_ANTIGRAVITY_THOUGHT_LEVEL=1`: a `thought_level` option the model write resets.
//! - `GOAT_ACP_ANTIGRAVITY_APPEND=1` (GOAT 2): advertise `_meta.antigravity.systemPrompt.append`.
//! - `GOAT_ACP_ANTIGRAVITY_AUTH_ERROR=no-browser` (GOAT 2): `authenticate` fails as the 1.5 CLI
//!   does without a display.
//! - `GOAT_ACP_ANTIGRAVITY_SESSION_AUTH=always` (GOAT 2): `session/new` keeps answering -32000.
//! - `GOAT_ACP_COMMANDS_DELAY_MS` (GOAT 2): list the command `late` that long after `session/new`.
//! - `GOAT_ACP_ANTIGRAVITY_HARNESS_FAILURE=pending`: print the harness failure on stderr during
//!   the prompt and never answer it.
//! - `GOAT_ACP_ANTIGRAVITY_INTERACTION=1` (GOAT 2): ask an `interaction_` permission question,
//!   the reply printed as `interaction: <json>`.
//! - `GOAT_ACP_ANTIGRAVITY_GOAT_MCP=1` (GOAT 2): ask permission for `Run mcp_goat_goat_thread_read?`,
//!   the reply printed as `goat mcp: <json>`.
//! - `GOAT_ACP_ANTIGRAVITY_SECURITY_WARNING=1` (GOAT 2): ask permission for a shell command whose
//!   `allow_always` carries `agy.security.warning`, the reply printed as `shell: <json>`.
//! - `GOAT_ACP_ANTIGRAVITY_UPDATE_STEPS=1` (GOAT 2): report a checklist as `update_steps` calls.
//! - `GOAT_ACP_ANTIGRAVITY_CLIENT_READ=<path>` (GOAT 2): a `client_view_file` call, an
//!   `fs/read_text_file` request for the path (reply printed as `read: <json>`), then the call
//!   failed with an unrelated step error.
//! - `GOAT_ACP_ANTIGRAVITY_COMMAND=1` (GOAT 2): a `run_command` call naming `CommandLine`.
//! - `GOAT_ACP_ANTIGRAVITY_SUBAGENT=1` (GOAT 2): an `invoke_subagent` call that fails.
//! - `GOAT_ACP_SESSION_FORK=1` (GOAT 2): advertise `sessionCapabilities.fork`; `session/fork`
//!   answers `fork-of-<sessionId>`, or -32602 when its `_meta.jetbrains.air.fork.messageId` is
//!   not one of `GOAT_ACP_FORK_KNOWN_MESSAGES` (comma separated).
//! - `GOAT_ACP_FORK_NEEDS_CONVERSATION=1` (GOAT 2): `session/fork` answers -32603 unless the profile
//!   (`GEMINI_HOME`) holds the source's `conversations/<id>.db`.
//! - `GOAT_ACP_ANTIGRAVITY_KEEPS_FILES=1` (GOAT 2): `session/new` leaves the session's files in the
//!   profile, as the CLI does.
//! - `GOAT_ACP_MCP_PRELOAD_MISSES=<n>` (GOAT 2): the first n session/new, load or resume calls answer without
//!   GOAT's tools, as `agy` does when an MCP server is slower than its preload limit. Later calls (and every
//!   call by default) model a finished preload: the bridge's report in `GOAT_ACP_MCP_READY_DIR`.
//! - `GOAT_ACP_FAIL_SETUP_FROM=<n>` (GOAT 2): the nth such call and every later one answer -32602 "Session not found".
//! - `GOAT_ACP_FX=1` (GOAT 2): the fx profile; `GOAT_ACP_FX_MODES` lists the modes (default
//!   `ask,code`), the session reports `ask`.
//! - `GOAT_ACP_FX_SUBAGENT=1` (GOAT 2): a `subagent` call whose clipped reply says it failed.
//! - `GOAT_ACP_ANTIGRAVITY_LOGIN_STATE=<file>` (GOAT 2): the profile's stored Google sign-in.
//!   Without the file, `authenticate` prints the CLI's sign-in link on stdout and never answers
//!   (as `agy acp` waits for the browser); with it, `authenticate` answers. `--login` (the
//!   `agy acp --login` code flow) prints a Google code-flow link, reads one line, and when it is
//!   `GOAT_ACP_ANTIGRAVITY_LOGIN_CODE` (default `4/mock-code`) writes the file and exits 0, else
//!   exits 1.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use goat2_engine_acp::mcp::ToolsReady;
use serde_json::{Value, json};

use super::{Agent, env, flag};

/// Counts one session setup call and models `agy`'s MCP preload for it. False: this call must fail
/// (`GOAT_ACP_FAIL_SETUP_FROM`).
fn preload_goat_tools(params: &Value) -> bool {
    static SETUPS: AtomicUsize = AtomicUsize::new(0);
    let count = |name: &str| env(name).and_then(|n| n.parse::<usize>().ok());
    let setup = SETUPS.fetch_add(1, Ordering::SeqCst) + 1;
    if count("GOAT_ACP_FAIL_SETUP_FROM").is_some_and(|from| setup >= from) {
        return false;
    }
    if setup <= count("GOAT_ACP_MCP_PRELOAD_MISSES").unwrap_or(0) {
        return true;
    }
    let ready_dir = params["mcpServers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|server| server["name"] == "goat")
        .flat_map(|server| server["env"].as_array().into_iter().flatten())
        .find(|var| var["name"] == "GOAT_ACP_MCP_READY_DIR")
        .and_then(|var| var["value"].as_str());
    if let Some(dir) = ready_dir {
        static BRIDGE: OnceLock<ToolsReady> = OnceLock::new();
        BRIDGE.get_or_init(|| ToolsReady::new(dir)).delivered();
    }
    true
}

/// The mock's Google code-flow link (`agy acp --login`).
pub const LOGIN_URL: &str = "https://accounts.google.com/o/oauth2/auth?client_id=mock&response_type=code&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=mock-state";

/// `<GEMINI_HOME>/antigravity-acp`, where the CLI keeps its sessions.
fn data_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(env("GEMINI_HOME").unwrap_or_default()).join("antigravity-acp")
}

/// The files one session leaves in the profile.
fn keep_files(session: &str) {
    let data = data_dir();
    for folder in ["conversations", "annotations", "brain"] {
        let _ = std::fs::create_dir_all(data.join(folder));
    }
    for suffix in ["db", "db-wal", "db-shm", "meta"] {
        let _ = std::fs::write(data.join(format!("conversations/{session}.{suffix}")), "x");
    }
    let _ = std::fs::write(data.join(format!("annotations/{session}.pbtxt")), "x");
    let logs = data.join(format!("brain/{session}/.system_generated/logs"));
    let _ = std::fs::create_dir_all(&logs);
    let _ = std::fs::write(logs.join("transcript.jsonl"), "{}\n");
}

/// `agy acp --login`: true when this process was the login (it has ended).
pub fn login(args: &[String]) -> bool {
    if !antigravity() || !args.iter().any(|a| a == "--login") {
        return false;
    }
    use std::io::{BufRead, Write};
    println!("Open this link to sign in with Google:");
    println!("{LOGIN_URL}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    let expected = env("GOAT_ACP_ANTIGRAVITY_LOGIN_CODE").unwrap_or_else(|| "4/mock-code".into());
    if line.trim() == expected
        && let Some(path) = env("GOAT_ACP_ANTIGRAVITY_LOGIN_STATE")
    {
        let _ = std::fs::write(path, "signed in");
        std::process::exit(0);
    }
    std::process::exit(1);
}

fn signed_out() -> bool {
    env("GOAT_ACP_ANTIGRAVITY_LOGIN_STATE").is_some_and(|p| !std::path::Path::new(&p).exists())
}

struct Profile {
    model: String,
    mode: String,
    thought: String,
    effort: String,
}

static STATE: Mutex<Option<Profile>> = Mutex::new(None);

struct CatalogModelSpec {
    value: String,
    name: String,
    thought_levels: Option<Vec<(String, String)>>,
    default_thought: Option<String>,
    meta: Option<Value>,
    fail_switch: bool,
    sign_out_on_switch: bool,
    hang_switch_fifo: Option<String>,
    drop_switch_response: bool,
    gate_switch_ready_fifo: Option<String>,
    gate_switch_go_fifo: Option<String>,
}

fn custom_catalog() -> Option<Vec<CatalogModelSpec>> {
    let raw = env("GOAT_ACP_ANTIGRAVITY_CATALOG_JSON")?;
    let items = serde_json::from_str::<Vec<Value>>(&raw).ok()?;
    let mut specs = Vec::new();
    for item in items {
        let Some(value) = item.get("value").and_then(Value::as_str) else {
            continue;
        };
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(value)
            .to_owned();
        let thought_levels = item
            .get("thought_levels")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|pair| {
                        let pair = pair.as_array()?;
                        let v = pair.first()?.as_str()?.to_owned();
                        let n = pair.get(1).and_then(Value::as_str).unwrap_or(&v).to_owned();
                        Some((v, n))
                    })
                    .collect::<Vec<_>>()
            });
        specs.push(CatalogModelSpec {
            value: value.to_owned(),
            name,
            thought_levels,
            default_thought: item
                .get("default_thought")
                .and_then(Value::as_str)
                .map(str::to_owned),
            meta: item.get("meta").cloned().filter(|m| !m.is_null()),
            fail_switch: item
                .get("fail_switch")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            sign_out_on_switch: item
                .get("sign_out_on_switch")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            hang_switch_fifo: item
                .get("hang_switch_fifo")
                .and_then(Value::as_str)
                .map(str::to_owned),
            drop_switch_response: item
                .get("drop_switch_response")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            gate_switch_ready_fifo: item
                .get("gate_switch_ready_fifo")
                .and_then(Value::as_str)
                .map(str::to_owned),
            gate_switch_go_fifo: item
                .get("gate_switch_go_fifo")
                .and_then(Value::as_str)
                .map(str::to_owned),
        });
    }
    (!specs.is_empty()).then_some(specs)
}

fn with_state<T>(f: impl FnOnce(&mut Profile) -> T) -> T {
    let mut state = STATE.lock().unwrap();
    let profile = state.get_or_insert_with(|| {
        let catalog = antigravity().then(custom_catalog).flatten();
        let initial_model = catalog
            .as_ref()
            .and_then(|c| c.first())
            .map(|m| m.value.clone())
            .unwrap_or_else(|| {
                if antigravity() {
                    "gemini-test-low".into()
                } else {
                    "fx-default".into()
                }
            });
        let initial_thought = catalog
            .as_ref()
            .and_then(|c| c.first())
            .and_then(|m| m.default_thought.clone())
            .unwrap_or_else(|| "high".into());
        Profile {
            model: initial_model,
            mode: if antigravity() {
                env("GOAT_ACP_INITIAL_MODE").unwrap_or_else(|| "default".into())
            } else {
                "ask".into()
            },
            thought: initial_thought,
            effort: "high".into(),
        }
    });
    f(profile)
}

fn antigravity() -> bool {
    flag("GOAT_ACP_ANTIGRAVITY")
}

fn fx() -> bool {
    flag("GOAT_ACP_FX")
}

fn antigravity_config_options() -> Value {
    let catalog = custom_catalog();
    with_state(|s| {
        let model_choices: Vec<Value> = if let Some(specs) = &catalog {
            specs
                .iter()
                .map(|m| {
                    let mut entry = json!({"value": m.value, "name": m.name});
                    if let Some(meta) = &m.meta {
                        entry["_meta"] = meta.clone();
                    }
                    entry
                })
                .collect()
        } else {
            vec![
                json!({"value": "gemini-test-low", "name": "Gemini Test Low"}),
                json!({"value": "gemini-test-high", "name": "Gemini Test High"}),
            ]
        };
        let mut options = vec![
            json!({"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": s.model,
                   "options": model_choices}),
            json!({"id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": s.mode,
                   "options": [{"value": "default", "name": "Default"}, {"value": "auto_edit", "name": "Auto edit"}, {"value": "yolo", "name": "YOLO"}]}),
        ];
        if let Some(specs) = &catalog {
            if let Some(active) = specs.iter().find(|m| m.value == s.model)
                && let Some(levels) = &active.thought_levels
            {
                let level_values: Vec<Value> = levels
                    .iter()
                    .map(|(v, n)| json!({"value": v, "name": n}))
                    .collect();
                options.push(json!({
                    "id": "thought_level",
                    "name": "Thinking Level",
                    "category": "thought_level",
                    "type": "select",
                    "currentValue": s.thought,
                    "options": level_values,
                }));
            }
        } else if flag("GOAT_ACP_ANTIGRAVITY_THOUGHT_LEVEL") {
            let mut levels = vec![
                json!({"value": "low", "name": "Low"}),
                json!({"value": "medium", "name": "Medium"}),
                json!({"value": "high", "name": "High"}),
            ];
            if s.model != "gemini-test-high" {
                levels.push(json!({"value": "xhigh", "name": "Extra"}));
            }
            options.push(json!({"id": "thought_level", "name": "Thinking Level", "category": "thought_level", "type": "select", "currentValue": s.thought, "options": levels}));
        }
        Value::Array(options)
    })
}

fn fx_modes() -> Value {
    let ids = env("GOAT_ACP_FX_MODES").unwrap_or_else(|| "ask,code".into());
    with_state(
        |s| json!({"currentModeId": s.mode, "availableModes": ids.split(',').map(|id| json!({"id": id, "name": id})).collect::<Vec<_>>()}),
    )
}

fn fx_config_options() -> Value {
    let efforts: Vec<Value> = ["auto", "low", "medium", "high", "xhigh", "max"]
        .iter()
        .map(|v| json!({"value": v, "name": v}))
        .collect();
    with_state(|s| {
        json!([
            {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": s.model,
             "options": [{"value": "fx-default", "name": "fx default"}, {"value": "fx-fast", "name": "fx fast"}]},
            {"id": "effort", "name": "Effort", "category": "thought_level", "type": "select", "currentValue": s.effort,
             "options": efforts}
        ])
    })
}

/// A request of the active profile; false leaves it to the shared agent.
pub fn handle_request(agent: &Arc<Agent>, id: &Value, method: &str, params: &Value) -> bool {
    if antigravity() {
        match method {
            "initialize" => {
                let mut caps = json!({
                    "loadSession": true,
                    "promptCapabilities": {"image": true, "audio": true, "embeddedContext": true},
                    "mcpCapabilities": {"http": true, "sse": true},
                    "sessionCapabilities": if env("GOAT_ACP_RESUME_SESSION").as_deref() == Some("0") {
                        json!({})
                    } else {
                        json!({"resume": {}})
                    }
                });
                if flag("GOAT_ACP_ANTIGRAVITY_APPEND") {
                    caps["_meta"] = json!({"antigravity": {"systemPrompt": {"append": true}}});
                }
                // GOAT 2 test knob (the shared agent answers or hangs on session/delete).
                if flag("GOAT_ACP_SESSION_DELETE") {
                    caps["sessionCapabilities"]["delete"] = json!({});
                }
                if flag("GOAT_ACP_SESSION_FORK") {
                    caps["sessionCapabilities"]["fork"] = json!({});
                }
                if flag("GOAT_ACP_LOGOUT") {
                    caps["auth"] = json!({"logout": {}});
                }
                agent.respond(id, json!({
                    "protocolVersion": 1,
                    "agentCapabilities": caps,
                    "authMethods": [
                        {"id": "oauth-personal", "name": "Log in with Google"},
                        {"id": "oauth-business", "name": "Log in with Gemini Enterprise"},
                        {"id": "gemini-api-key", "name": "Gemini API key"},
                        {"id": "agent-platform", "name": "Gemini Enterprise Agent Platform"}
                    ],
                    "agentInfo": {"name": "antigravity-acp", "title": "Google Antigravity", "version": env("GOAT_ACP_AGENT_VERSION").unwrap_or_else(|| "1.5.1".into())}
                }));
            }
            "authenticate" => {
                let method_id = params
                    .get("methodId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if env("GOAT_ACP_ANTIGRAVITY_AUTH_ERROR").as_deref() == Some("no-browser") {
                    agent.error(
                        id,
                        -32603,
                        "No browser is available here. Run agy acp --login in a terminal.",
                    );
                } else if method_id != "oauth-personal"
                    && method_id != "oauth-business"
                    && !(method_id == "gemini-api-key" && env("GEMINI_API_KEY").is_some())
                    && !(method_id == "agent-platform" && env("GOOGLE_API_KEY").is_some())
                {
                    agent.error(
                        id,
                        -32602,
                        &format!("Mock Antigravity rejected auth method {method_id}."),
                    );
                } else if signed_out() {
                    // agy acp: the sign-in link, then a wait on the browser that never ends here.
                    use std::io::Write;
                    let mut out = agent.out.lock().unwrap();
                    let _ = writeln!(
                        out,
                        "Open the following link to authenticate the ACP server: https://accounts.google.com/o/oauth2/v2/auth?response_type=code&redirect_uri=http%3A%2F%2F127.0.0.1%3A40111%2F&state=mock"
                    );
                    let _ = out.flush();
                } else {
                    agent.respond(id, json!({}));
                }
            }
            "session/new" => {
                if env("GOAT_ACP_ANTIGRAVITY_SESSION_AUTH").as_deref() == Some("always") {
                    agent.error(id, -32000, "Authentication required");
                    return true;
                }
                preload_goat_tools(params);
                let session_id =
                    env("GOAT_ACP_SESSION_ID").unwrap_or_else(|| "mock-session-1".to_owned());
                if flag("GOAT_ACP_ANTIGRAVITY_KEEPS_FILES") {
                    keep_files(&session_id);
                }
                agent.respond(
                    id,
                    json!({"sessionId": session_id, "configOptions": antigravity_config_options()}),
                );
                if flag("GOAT_ACP_EMIT_COMMANDS") {
                    agent.update(
                        &session_id,
                        json!({
                            "sessionUpdate": "available_commands_update",
                            "availableCommands": [{"name": "review", "description": "Review the diff"}]
                        }),
                    );
                }
                if let Some(delay) = env("GOAT_ACP_COMMANDS_DELAY_MS").and_then(|v| v.parse().ok())
                {
                    let (agent, session_id) = (std::sync::Arc::clone(agent), session_id.clone());
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(delay));
                        agent.update(
                            &session_id,
                            json!({
                                "sessionUpdate": "available_commands_update",
                                "availableCommands": [{"name": "late", "description": "Listed late"}]
                            }),
                        );
                    });
                }
            }
            "session/resume" | "session/load" => {
                if !preload_goat_tools(params) || flag("GOAT_ACP_ANTIGRAVITY_STALE_RESUME") {
                    agent.error(id, -32602, "Session not found");
                    return true;
                }
                let session = params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or("mock-session-1")
                    .to_owned();
                if method == "session/load" && flag("GOAT_ACP_EMIT_LOAD_REPLAY") {
                    agent.update(&session, json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "REPLAY_USER_TURN_1"}}));
                    agent.update(&session, json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "REPLAY_THOUGHT_TURN_1"}}));
                    agent.update(&session, json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "REPLAY_ASSISTANT_111411_CHARS"}}));
                    agent.update(&session, json!({"sessionUpdate": "tool_call", "toolCallId": "replay-tool-1", "title": "Replay old tool", "kind": "read", "status": "in_progress"}));
                    agent.update(&session, json!({"sessionUpdate": "tool_call_update", "toolCallId": "replay-tool-1", "status": "completed"}));
                    agent.update(&session, json!({"sessionUpdate": "config_option_update", "configOptions": antigravity_config_options()}));
                }
                let modes = with_state(|s| {
                    json!({"currentModeId": s.mode, "availableModes": [
                    {"id": "default", "name": "Default"}, {"id": "auto_edit", "name": "Auto edit"}, {"id": "yolo", "name": "YOLO"}]})
                });
                agent.respond(
                    id,
                    json!({"modes": modes, "configOptions": antigravity_config_options()}),
                );
            }
            "session/set_config_option" => {
                let value = params
                    .get("value")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                if params.get("configId").and_then(Value::as_str) == Some("model")
                    && let Some(catalog) = custom_catalog()
                    && let Some(spec) = catalog.iter().find(|m| m.value == value)
                {
                    if spec.fail_switch {
                        agent.error(
                            id,
                            -32602,
                            &format!("Mock Antigravity rejected model {value}."),
                        );
                        return true;
                    }
                    if spec.sign_out_on_switch {
                        use std::io::Write;
                        let mut out = agent.out.lock().unwrap();
                        let _ = writeln!(
                            out,
                            "Open the following link to authenticate the ACP server: https://accounts.google.com/o/oauth2/v2/auth?response_type=code&redirect_uri=http%3A%2F%2F127.0.0.1%3A40111%2F&state=mock-switch"
                        );
                        let _ = out.flush();
                        return true;
                    }
                    if let Some(fifo) = &spec.hang_switch_fifo {
                        use std::io::Write;
                        let mut pipe = std::fs::OpenOptions::new().write(true).open(fifo).unwrap();
                        let _ = writeln!(pipe, "switch");
                        let _ = pipe.flush();
                        // Keep the pipe open and never reply until killed.
                        std::mem::forget(pipe);
                        return true;
                    }
                    if spec.drop_switch_response {
                        // Silently never answer this request while staying responsive to later ones.
                        return true;
                    }
                    if let (Some(ready_fifo), Some(go_fifo)) = (
                        spec.gate_switch_ready_fifo.clone(),
                        spec.gate_switch_go_fifo.clone(),
                    ) {
                        let agent = Arc::clone(agent);
                        let id = id.clone();
                        let default_thought = spec.default_thought.clone();
                        std::thread::spawn(move || {
                            use std::io::Write;
                            if let Ok(mut ready) =
                                std::fs::OpenOptions::new().write(true).open(&ready_fifo)
                            {
                                let _ = writeln!(ready, "ready");
                                let _ = ready.flush();
                            }
                            let _ = std::fs::read_to_string(&go_fifo);
                            with_state(|s| {
                                s.model = value;
                                if let Some(default_thought) = &default_thought {
                                    s.thought = default_thought.clone();
                                }
                            });
                            agent.respond(
                                &id,
                                json!({"configOptions": antigravity_config_options()}),
                            );
                        });
                        return true;
                    }
                    with_state(|s| {
                        s.model = value;
                        if let Some(default_thought) = &spec.default_thought {
                            s.thought = default_thought.clone();
                        }
                    });
                    agent.respond(id, json!({"configOptions": antigravity_config_options()}));
                    return true;
                }
                with_state(|s| match params.get("configId").and_then(Value::as_str) {
                    Some("mode") => s.mode = value,
                    Some("model") => {
                        if flag("GOAT_ACP_ANTIGRAVITY_THOUGHT_LEVEL") {
                            s.thought = if value == "gemini-test-high" {
                                "medium"
                            } else {
                                "high"
                            }
                            .into();
                        }
                        s.model = value;
                    }
                    Some("thought_level") => s.thought = value,
                    _ => {}
                });
                agent.respond(id, json!({"configOptions": antigravity_config_options()}));
            }
            "session/set_mode" => {
                let mode = params
                    .get("modeId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                with_state(|s| s.mode = mode);
                agent.respond(id, json!({}));
            }
            "session/fork" if flag("GOAT_ACP_SESSION_FORK") => {
                let source = params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if flag("GOAT_ACP_FORK_NEEDS_CONVERSATION")
                    && !data_dir()
                        .join(format!("conversations/{source}.db"))
                        .is_file()
                {
                    agent.error(id, -32603, "conversation not found");
                    return true;
                }
                let known = env("GOAT_ACP_FORK_KNOWN_MESSAGES").unwrap_or_default();
                match params
                    .pointer("/_meta/jetbrains/air/fork/messageId")
                    .and_then(Value::as_str)
                {
                    Some(message) if !known.split(',').any(|k| k.trim() == message) => {
                        agent.error(
                            id,
                            -32602,
                            &format!("Invalid params: unknown messageId {message}"),
                        );
                    }
                    _ => agent.respond(id, json!({"sessionId": format!("fork-of-{source}")})),
                }
            }
            _ => return false,
        }
        return true;
    }
    if fx() {
        match method {
            "session/new" | "session/load" => {
                agent.respond(id, json!({"sessionId": params.get("sessionId").cloned().unwrap_or(json!("mock-session-1")), "modes": fx_modes(), "configOptions": fx_config_options()}));
            }
            "session/set_config_option" => {
                let value = params
                    .get("value")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                with_state(|s| match params.get("configId").and_then(Value::as_str) {
                    Some("mode") => s.mode = value,
                    Some("model") => s.model = value,
                    Some("effort") => s.effort = value,
                    _ => {}
                });
                agent.respond(id, json!({"configOptions": fx_config_options()}));
            }
            "session/set_mode" => {
                let mode = params
                    .get("modeId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                with_state(|s| s.mode = mode);
                agent.respond(id, json!({}));
            }
            _ => return false,
        }
        return true;
    }
    false
}

fn say(agent: &Agent, session: &str, text: String) {
    agent.update(
        session,
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}),
    );
}

fn permission(agent: &Agent, session: &str, tool_call: Value, options: Value) -> Value {
    let answer = agent.request(
        "session/request_permission",
        json!({"sessionId": session, "toolCall": tool_call, "options": options}),
    );
    answer.get("outcome").cloned().unwrap_or(answer)
}

/// Prompt-time scenarios of the profiles, before the shared reply. True when the prompt is
/// answered (or deliberately left open) here.
pub fn prompt(agent: &Arc<Agent>, session: &str) -> bool {
    if env("GOAT_ACP_ANTIGRAVITY_HARNESS_FAILURE").as_deref() == Some("pending") {
        say(agent, session, "working".into());
        eprintln!(
            "I1022 11:04:37.910207 1865358 local_connection.py:551] harness stderr: Agent run failed: failed to handle call hook response: no pending hook for ID hook_request_2"
        );
        return true;
    }
    if flag("GOAT_ACP_ANTIGRAVITY_INTERACTION") {
        let request_session =
            env("GOAT_ACP_ANTIGRAVITY_INTERACTION_SESSION").unwrap_or_else(|| session.to_owned());
        let outcome = permission(
            agent,
            &request_session,
            json!({"toolCallId": "interaction_1", "title": "Which file should I edit?", "status": "pending"}),
            json!([{"optionId": "opt-a", "name": "src/a.rs", "kind": "allow_once"}, {"optionId": "opt-b", "name": "src/b.rs", "kind": "allow_once"}]),
        );
        say(agent, session, format!("interaction: {outcome}\n"));
    }
    if flag("GOAT_ACP_ANTIGRAVITY_GOAT_MCP") {
        let outcome = permission(
            agent,
            session,
            json!({"toolCallId": "goat-1", "title": "Run mcp_goat_goat_thread_read?", "kind": "other", "status": "pending", "rawInput": {"threadId": "t"}}),
            json!([{"optionId": "once", "name": "Allow", "kind": "allow_once"}, {"optionId": "no", "name": "Deny", "kind": "reject_once"}]),
        );
        say(agent, session, format!("goat mcp: {outcome}\n"));
    }
    if flag("GOAT_ACP_ANTIGRAVITY_SECURITY_WARNING") {
        let outcome = permission(
            agent,
            session,
            json!({"toolCallId": "shell-1", "title": "Run command?", "kind": "execute", "status": "pending", "rawInput": {"CommandLine": "npm test"}}),
            json!([
                {"optionId": "once", "name": "Allow", "kind": "allow_once"},
                {"optionId": "always", "name": "Always", "kind": "allow_always", "_meta": {"agy.security.warning": {"title": "Shell", "message": "Allows any npm command in this conversation."}}},
                {"optionId": "no", "name": "Deny", "kind": "reject_once"}
            ]),
        );
        say(agent, session, format!("shell: {outcome}\n"));
    }
    if flag("GOAT_ACP_ANTIGRAVITY_UPDATE_STEPS") {
        agent.update(session, json!({"sessionUpdate": "tool_call", "toolCallId": "steps-1", "title": "Run update_steps", "status": "pending",
            "rawInput": {"steps": [{"title": "Read the code", "status": "done"}, {"title": "Fix it", "status": "in_progress"}]}}));
        agent.update(session, json!({"sessionUpdate": "tool_call_update", "toolCallId": "steps-1", "status": "completed"}));
    }
    if let Some(path) = env("GOAT_ACP_ANTIGRAVITY_CLIENT_READ") {
        agent.update(session, json!({"sessionUpdate": "tool_call", "toolCallId": "read-1", "title": "Running client_view_file", "kind": "read", "status": "in_progress", "locations": [{"path": path}]}));
        let reply = agent.request(
            "fs/read_text_file",
            json!({"sessionId": session, "path": path, "line": 2, "limit": 1}),
        );
        say(agent, session, format!("read: {reply}\n"));
        agent.update(session, json!({"sessionUpdate": "tool_call_update", "toolCallId": "read-1", "status": "failed", "rawOutput": "step 7 failed: unrelated"}));
    }
    if flag("GOAT_ACP_ANTIGRAVITY_COMMAND") {
        agent.update(session, json!({"sessionUpdate": "tool_call", "toolCallId": "cmd-1", "title": "run_command", "status": "pending", "rawInput": {"CommandLine": "cargo test", "Cwd": "/w"}}));
        agent.update(session, json!({"sessionUpdate": "tool_call_update", "toolCallId": "cmd-1", "status": "completed", "rawOutput": {"exitCode": 0, "combinedOutput": "ok\n"}}));
    }
    if flag("GOAT_ACP_ANTIGRAVITY_SUBAGENT") {
        agent.update(session, json!({"sessionUpdate": "tool_call", "toolCallId": "agent-1", "title": "Run invoke_subagent", "status": "in_progress",
            "rawInput": {"Role": "reviewer", "Prompt": "Check the diff"}}));
        agent.update(session, json!({"sessionUpdate": "tool_call_update", "toolCallId": "agent-1", "status": "failed", "rawOutput": "child crashed"}));
    }
    if flag("GOAT_ACP_FX_SUBAGENT") {
        agent.update(session, json!({"sessionUpdate": "tool_call", "toolCallId": "sub-1", "name": "subagent", "title": "subagent", "status": "in_progress",
            "rawInput": {"action": "run", "task": "Review the diff"}}));
        agent.update(session, json!({"sessionUpdate": "tool_call_update", "toolCallId": "sub-1", "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": "{\"ok\":false,\"result\":\"the review found two prob"}}]}));
    }
    false
}
