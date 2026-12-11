//! Offline Cursor ACP fixture. Each line is a JSON-RPC message.
//!
//! `FAKE_CURSOR_SCENARIO=mcp` lists GOAT's tools through the stdio server the client handed
//! `session/new` (as cursor-agent does for ACP session MCP servers) and then calls one in the shape the
//! installed cursor-agent 2026.09.18 sends (crate::mcp_identity): a `tool_call` with
//! `rawInput {providerIdentifier, toolName, args}` and a `session/request_permission` whose `toolCall`
//! has only its id, `"<name>: <tool>"` title, kind and the arguments as JSON text.
//! `--mcp-bridge` runs GOAT's shipped stdio bridge code so tests can hand this binary to the driver
//! as the bridge.
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::sync::Mutex;

/// The `mcpServers` of the latest `session/new` / `session/load`.
static MCP_SERVERS: Mutex<Option<Value>> = Mutex::new(None);

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// Start the stdio `goat` server from `session/new` and list its tools over MCP ("" on failure).
fn stdio_goat_tools() -> String {
    let servers = MCP_SERVERS.lock().unwrap().clone().unwrap_or(Value::Null);
    let Some(server) = servers
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["name"] == "goat" && s["command"].is_string())
    else {
        return String::new();
    };
    let mut command = std::process::Command::new(server["command"].as_str().unwrap_or_default());
    goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
    for arg in server["args"].as_array().into_iter().flatten() {
        command.arg(arg.as_str().unwrap_or_default());
    }
    for var in server["env"].as_array().into_iter().flatten() {
        command.env(
            var["name"].as_str().unwrap_or_default(),
            var["value"].as_str().unwrap_or_default(),
        );
    }
    command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let Ok(mut child) = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()) else {
        return String::new();
    };
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        return String::new();
    };
    for message in [
        json!({"jsonrpc":"2.0", "id":1, "method":"initialize", "params":{"protocolVersion":"2025-06-18", "capabilities":{}, "clientInfo":{"name":"fake-cursor", "version":"0"}}}),
        json!({"jsonrpc":"2.0", "method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0", "id":2, "method":"tools/list"}),
    ] {
        let _ = writeln!(stdin, "{message}");
    }
    let mut names = Vec::new();
    for line in io::BufReader::new(stdout).lines() {
        let Ok(message) = serde_json::from_str::<Value>(&line.unwrap_or_default()) else {
            continue;
        };
        if message["id"] == 2 {
            names = message["result"]["tools"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t["name"].as_str().map(str::to_owned))
                .collect();
            break;
        }
    }
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    names.join(",")
}

/// The MCP call of the `mcp` scenario, then its permission request (id 900).
fn mcp_call() -> io::Result<()> {
    update(
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":format!("stdio mcp tools: {}\n", stdio_goat_tools())}}),
    )?;
    let server = env("FAKE_CURSOR_MCP_SERVER").unwrap_or_else(|| "goat".into());
    let tool = env("FAKE_CURSOR_MCP_TOOL").unwrap_or_else(|| "goat_screen_run".into());
    let name = env("FAKE_CURSOR_MCP_NAME").unwrap_or_else(|| server.clone());
    let args: Value = env("FAKE_CURSOR_MCP_ARGS")
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| json!({"code":"SOURCE_CANARY"}));
    update(
        json!({"sessionUpdate":"tool_call","toolCallId":"mcp-1","title":format!("{server}: {tool}"),"kind":"other","status":"pending","rawInput":{"providerIdentifier":server,"toolName":tool,"args":args}}),
    )?;
    update(
        json!({"sessionUpdate":"tool_call_update","toolCallId":"mcp-1","status":"in_progress"}),
    )?;
    let pretty = serde_json::to_string_pretty(&args).unwrap_or_default();
    emit(
        json!({"jsonrpc":"2.0","id":900,"method":"session/request_permission","params":{"sessionId":"cursor-session","toolCall":{"toolCallId":"mcp-1","title":format!("{name}: {tool}"),"kind":"other","status":"pending","content":[{"type":"content","content":{"type":"text","text":format!("```json\n{pretty}\n```")}}]},"options":[{"optionId":"allow-once","name":"Allow once","kind":"allow_once"},{"optionId":"allow-always","name":"Allow always","kind":"allow_always"},{"optionId":"reject-once","name":"Reject","kind":"reject_once"}]}}),
    )
}

fn emit(value: Value) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{value}")?;
    out.flush()
}
fn log(value: &Value) -> io::Result<()> {
    if let Some(path) = std::env::var_os("FAKE_CURSOR_LOG") {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        writeln!(file, "{value}")?;
    }
    Ok(())
}
fn reply(id: &Value, result: Value) -> io::Result<()> {
    emit(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
fn update(update: Value) -> io::Result<()> {
    emit(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"cursor-session","update":update}}),
    )
}
fn finish(id: &Value) -> io::Result<()> {
    update(
        json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"thinking"}}),
    )?;
    update(
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hello from Cursor"}}),
    )?;
    update(
        json!({"sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Read file","kind":"read","status":"in_progress"}),
    )?;
    update(json!({"sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"completed"}))?;
    update(json!({"sessionUpdate":"usage_update","used":123,"size":1000}))?;
    reply(id, json!({"stopReason":"end_turn"}))
}
fn child(update_value: Value) -> io::Result<()> {
    emit(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"agent-1","update":update_value}}),
    )
}
/// A subagent in cursor-agent 2026.09.18's shapes: the parent's task tool call, `subagent_spawned`
/// (before or after the call with `FAKE_CURSOR_SPAWN_FIRST=1`), the child's own updates on its
/// session, `subagent_state_update`, then the task call's completion.
fn subagent(id: &Value) -> io::Result<()> {
    let spawned = json!({"sessionUpdate":"subagent_spawned","subagentSessionId":"agent-1","name":"explore","task":"Find the entry point","capabilities":{},"_meta":{"cursor":{"toolCallId":"task-1","agentId":"agent-1"}}});
    let task = json!({"sessionUpdate":"tool_call","toolCallId":"task-1","title":"Task: Explore the repo","kind":"other","status":"pending","rawInput":{"_toolName":"task","prompt":"Find the entry point","description":"Explore the repo","subagentType":"explore"}});
    if env("FAKE_CURSOR_SPAWN_FIRST").is_some() {
        update(spawned.clone())?;
        update(task)?;
    } else {
        update(task)?;
        update(spawned)?;
    }
    update(
        json!({"sessionUpdate":"tool_call_update","toolCallId":"task-1","status":"in_progress"}),
    )?;
    child(
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"child found main.rs"}}),
    )?;
    child(
        json!({"sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Read main.rs","kind":"read","status":"pending","rawInput":{"path":"main.rs"}}),
    )?;
    child(json!({"sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"completed"}))?;
    update(
        json!({"sessionUpdate":"subagent_state_update","subagentSessionId":"agent-1","state":"completed","_meta":{"cursor":{"toolCallId":"task-1","agentId":"agent-1"}}}),
    )?;
    update(
        json!({"sessionUpdate":"tool_call_update","toolCallId":"task-1","status":"completed","rawOutput":{"durationMs":5,"isBackground":false}}),
    )?;
    update(
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"parent done"}}),
    )?;
    reply(id, json!({"stopReason":"end_turn"}))
}
fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let scenario = std::env::var("FAKE_CURSOR_SCENARIO").unwrap_or_default();
    let grok = std::env::var("FAKE_CURSOR_IDENTITY").is_ok_and(|v| v == "grok");
    log(
        &json!({"argv": args, "configDir": std::env::var("CURSOR_CONFIG_DIR").ok(), "apiKey": std::env::var("CURSOR_API_KEY").ok()}),
    )?;
    if args == ["--mcp-bridge"] {
        let (Some(endpoint), Some(authorization)) = (
            env("GOAT_ACP_MCP_ENDPOINT"),
            env("GOAT_ACP_MCP_AUTHORIZATION"),
        ) else {
            std::process::exit(2);
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let _ = runtime.block_on(goat2_engine_acp::mcp::run_stdio_bridge(
            endpoint,
            authorization,
            tokio::io::stdin(),
            tokio::io::stdout(),
        ));
        return Ok(());
    }
    if args.iter().any(|s| s == "login") {
        println!("Open https://cursor.example.test/login to sign in");
        return Ok(());
    }
    if args.iter().any(|s| s == "logout") {
        println!("Logged out");
        return Ok(());
    }
    if args.iter().any(|s| s == "--version") {
        println!("{} 2026.12.01", if grok { "grok" } else { "cursor-agent" });
        return Ok(());
    }
    if args.iter().any(|s| s == "--list-models") {
        println!(
            "Available models:

test-model - Test model (current)
other-model - Other model"
        );
        return Ok(());
    }
    if args.iter().any(|s| s == "status") {
        println!(
            "{}",
            if scenario == "auth" {
                "Not logged in"
            } else {
                "Logged in as test@example.test"
            }
        );
        return Ok(());
    }
    let mut pending: Option<Value> = None;
    for line in io::stdin().lock().lines() {
        let line = line?;
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        log(&msg)?;
        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        match method {
            "initialize" => {
                // cursor-agent offers subagents only to a client that asks for them.
                let caps = &msg["params"]["clientCapabilities"];
                let subagents = caps
                    .get("subagents")
                    .is_some_and(|v| v.is_object() || v == true)
                    || caps["_meta"]
                        .get("subagents")
                        .is_some_and(|v| v.is_object() || v == true);
                let mut session_caps = json!({"list":{}});
                if subagents {
                    session_caps["subagents"] = json!({});
                }
                reply(
                    &id,
                    json!({"protocolVersion":1,"agentInfo":{"name":if grok {"grok"} else {"cursor-agent"},"version":"2026.12.01"},"agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true},"mcpCapabilities":{"http":true},"sessionCapabilities":session_caps}}),
                )?
            }
            "authenticate" => reply(&id, json!({}))?,
            "session/new" | "session/load" => {
                *MCP_SERVERS.lock().unwrap() = msg["params"].get("mcpServers").cloned();
                if scenario == "auth" {
                    emit(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Authentication required"}}),
                    )?;
                } else {
                    let modes = if scenario == "ask-mode" {
                        json!([{"id":"agent","name":"Agent"},{"id":"ask","name":"Ask"}])
                    } else {
                        json!([{"id":"agent","name":"Agent"},{"id":"ask","name":"Ask"},{"id":"plan","name":"Plan"}])
                    };
                    reply(
                        &id,
                        json!({"sessionId":"cursor-session","modes":{"currentModeId":"agent","availableModes":modes},"configOptions":[{"id":"model","name":"Model","type":"select","currentValue":"test-model","options":[{"value":"test-model","name":"Test model"}]}]}),
                    )?;
                }
            }
            "session/set_mode" | "session/set_config_option" => reply(&id, json!({}))?,
            "cursor/list_available_models" => reply(
                &id,
                json!({"models":[{"value":"test-model","name":"Test model","configOptions":[]}]}),
            )?,
            "session/prompt" => match scenario.as_str() {
                "crash" => return Ok(()),
                "hang" => {
                    // Proof for the test that the prompt is running before it interrupts.
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"working"}}),
                    )?;
                    pending = Some(id);
                }
                "mcp" => {
                    pending = Some(id);
                    mcp_call()?;
                }
                "subagent" => subagent(&id)?,
                "permission" | "question" | "plan" => {
                    let (method, params) = match scenario.as_str() {
                        "permission" => (
                            "session/request_permission",
                            json!({"sessionId":"cursor-session","toolCall":{"toolCallId":"permission-1","title":"rm -rf build","kind":"execute","rawInput":{"command":"rm -rf build"}},"options":[{"optionId":"allow-once","name":"Allow once","kind":"allow_once"},{"optionId":"allow-always","name":"Allow always","kind":"allow_always"},{"optionId":"reject-once","name":"Reject","kind":"reject_once"}]}),
                        ),
                        "question" => (
                            "cursor/ask_question",
                            json!({"sessionId":"cursor-session","questions":[{"id":"q1","question":"Which?","options":[{"id":"a","label":"A"}]}]}),
                        ),
                        _ => (
                            "cursor/create_plan",
                            json!({"sessionId":"cursor-session","plan":"Do the work"}),
                        ),
                    };
                    pending = Some(id);
                    emit(json!({"jsonrpc":"2.0","id":900,"method":method,"params":params}))?;
                }
                "todos" => {
                    emit(
                        json!({"jsonrpc":"2.0","method":"cursor/update_todos","params":{"sessionId":"cursor-session","todos":[{"id":"1","content":"Do work","status":"pending"}]}}),
                    )?;
                    finish(&id)?;
                }
                // cursor-agent 2026.09.18 sends its extension calls as requests (ACP SDK extMethod)
                // without a sessionId; the prompt finishes once the last one is answered.
                "todo-requests" => {
                    pending = Some(id);
                    emit(
                        json!({"jsonrpc":"2.0","id":901,"method":"cursor/update_todos","params":{"toolCallId":"todo-1","merge":false,"todos":[{"id":"1","content":"Read code","status":"in_progress"},{"id":"2","content":"Write tests","status":"pending"}]}}),
                    )?;
                    emit(
                        json!({"jsonrpc":"2.0","id":902,"method":"cursor/update_todos","params":{"toolCallId":"todo-2","merge":true,"todos":[{"id":"1","content":"Read code","status":"completed"},{"id":"3","content":"Ship","status":"pending"}]}}),
                    )?;
                    emit(
                        json!({"jsonrpc":"2.0","id":903,"method":"cursor/task","params":{"toolCallId":"task-1","description":"Explore","prompt":"Look around","subagentType":"explore","durationMs":12}}),
                    )?;
                }
                _ => finish(&id)?,
            },
            "session/cancel" => {
                if let Some(id) = pending.take() {
                    reply(&id, json!({"stopReason":"cancelled"}))?;
                }
            }
            "" if id == json!(900) => {
                if let Some(id) = pending.take() {
                    finish(&id)?;
                }
            }
            "" if id == json!(903) => {
                if let Some(id) = pending.take() {
                    finish(&id)?;
                }
            }
            // Answers to the fixture's other requests.
            "" => {}
            _ if !id.is_null() => reply(&id, json!({}))?,
            _ => {}
        }
    }
    Ok(())
}
