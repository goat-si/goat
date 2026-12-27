//! Offline Cursor ACP fixture. Each line is a JSON-RPC message.
//!
//! `FAKE_CURSOR_SCENARIO=mcp` lists GOAT's tools through the stdio server the client handed
//! `session/new` (as cursor-agent does for ACP session MCP servers) and then calls one in the shape the
//! installed cursor-agent 2026.09.18 sends (crate::mcp_identity): a `tool_call` with
//! `rawInput {providerIdentifier, toolName, args}` and a `session/request_permission` whose `toolCall`
//! has only its id, `"<name>: <tool>"` title, kind and the arguments as JSON text.
//! `--mcp-bridge` runs GOAT's shipped stdio bridge code so tests can hand this binary to the driver
//! as the bridge.
//!
//! Shapes added from cursor-agent 2026.12.23: `FAKE_CURSOR_SCENARIO=models` keeps the parameterized picker's
//! config options (each model lists its own; a value it does not list is -32602), `ask-fallback` asks a
//! question through `session/request_permission`, `background` leaves a subagent running after the prompt
//! answers, `error-chunk` ends a failed run with `end_turn` and the error as its last text, and `image` names
//! a generated file only in the `cursor/generate_image` request after the call. `FAKE_CURSOR_REJECT_TRUST`
//! is a CLI without `--trust`, `FAKE_CURSOR_REQUIRE_TRUST` one that refuses an untrusted folder, and
//! `FAKE_CURSOR_STORE` writes the session's files as the CLI does.
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::sync::Mutex;

/// The `mcpServers` of the latest `session/new` / `session/load`.
static MCP_SERVERS: Mutex<Option<Value>> = Mutex::new(None);

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

fn session_id() -> String {
    env("FAKE_CURSOR_SESSION_ID").unwrap_or_else(|| "cursor-session".into())
}

/// The session's folder under the config folder, as `src/acp/acp-storage.ts` lays it out.
fn store_session() -> io::Result<()> {
    let (Some(_), Some(config)) = (env("FAKE_CURSOR_STORE"), env("CURSOR_CONFIG_DIR")) else {
        return Ok(());
    };
    let dir = std::path::Path::new(&config)
        .join("acp-sessions")
        .join(session_id());
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("meta.json"),
        json!({"schemaVersion":1,"cwd":std::env::current_dir()?}).to_string(),
    )?;
    std::fs::write(dir.join("store.db"), "fixture")
}

/// The parameterized picker's state: the model, its parameters and the mode.
struct Picker {
    mode: String,
    model: String,
    params: Vec<(&'static str, String)>,
}

type Param = (&'static str, &'static str, &'static [&'static str]);

/// Each model's own parameters: (id, category, values), the first value being the default.
/// `thinking` is a `thought_level` option too, as in the CLI (`isThoughtLevelParameter`).
fn parameters(model: &str) -> &'static [Param] {
    match model {
        "gpt-5.1" => &[
            (
                "effort",
                "thought_level",
                &["medium", "low", "high", "extra-high"],
            ),
            ("fast", "model_config", &["false", "true"]),
        ],
        "claude-opus-4-8" => &[
            ("thinking", "thought_level", &["false", "true"]),
            ("reasoning", "thought_level", &["high", "low", "xhigh"]),
            ("context", "model_config", &["200k", "1m"]),
        ],
        _ => &[],
    }
}

const PICKER_MODELS: [&str; 3] = ["default", "gpt-5.1", "claude-opus-4-8"];

impl Picker {
    fn new() -> Self {
        Self {
            mode: "agent".into(),
            model: "default".into(),
            params: Vec::new(),
        }
    }
    fn options(&self) -> Value {
        let values = |list: &[&str]| -> Vec<Value> {
            list.iter().map(|v| json!({"value":v,"name":v})).collect()
        };
        let mut options = vec![
            json!({"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":self.mode,"options":values(&["agent","plan","ask"])}),
            json!({"id":"model","name":"Model","category":"model","type":"select","currentValue":self.model,"options":values(&PICKER_MODELS)}),
        ];
        for (id, category, list) in parameters(&self.model) {
            let current = self
                .params
                .iter()
                .find(|(known, _)| known == id)
                .map_or(list[0], |(_, value)| value.as_str());
            options.push(json!({"id":id,"name":id,"category":category,"type":"select","currentValue":current,"options":values(list)}));
        }
        Value::Array(options)
    }
    /// One `session/set_config_option`, or why the CLI refuses it.
    fn set(&mut self, id: &str, value: &str) -> Result<(), String> {
        match id {
            "mode" if ["agent", "plan", "ask"].contains(&value) => self.mode = value.into(),
            "mode" => return Err(format!("Invalid mode value: {value}")),
            "model" if PICKER_MODELS.contains(&value) => {
                self.model = value.into();
                self.params.clear();
            }
            "model" => return Err(format!("Invalid model value: {value}")),
            _ => {
                let Some((known, _, list)) = parameters(&self.model)
                    .iter()
                    .find(|(known, _, _)| *known == id)
                else {
                    return Err(format!("Unknown model config option: {id}"));
                };
                if !list.contains(&value) {
                    return Err(format!("Invalid value for {id}: {value}"));
                }
                self.params.retain(|(name, _)| name != known);
                self.params.push((known, value.into()));
            }
        }
        Ok(())
    }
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
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session_id(),"update":update}}),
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
/// A background subagent as cursor-agent reports it: the task call completes with
/// `isBackground`, the prompt answers, and the child ends later. With
/// `FAKE_CURSOR_NO_CHILD_FRAMES` the CLI has no child stream, so nothing ever reports that end.
fn background(id: &Value) -> io::Result<()> {
    let frames = env("FAKE_CURSOR_NO_CHILD_FRAMES").is_none();
    update(
        json!({"sessionUpdate":"tool_call","toolCallId":"task-1","title":"Task: Subagent task","kind":"other","status":"pending","rawInput":{"_toolName":"task","prompt":"Find the entry point","subagentType":"explore"}}),
    )?;
    if frames {
        update(
            json!({"sessionUpdate":"subagent_spawned","subagentSessionId":"agent-1","name":"explore","task":"Find the entry point","capabilities":{},"_meta":{"cursor":{"toolCallId":"task-1","agentId":"agent-1","model":"composer-2"}}}),
        )?;
    }
    update(
        json!({"sessionUpdate":"tool_call_update","toolCallId":"task-1","status":"in_progress"}),
    )?;
    update(
        json!({"sessionUpdate":"tool_call_update","toolCallId":"task-1","status":"completed","rawOutput":{"isBackground":true}}),
    )?;
    emit(
        json!({"jsonrpc":"2.0","id":905,"method":"cursor/task","params":{"toolCallId":"task-1","description":"","prompt":"Find the entry point","subagentType":"explore","model":"composer-2","agentId":"agent-1"}}),
    )?;
    update(
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"started it"}}),
    )?;
    reply(id, json!({"stopReason":"end_turn"}))?;
    if frames {
        std::thread::sleep(std::time::Duration::from_millis(300));
        child(
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"child found main.rs"}}),
        )?;
        update(
            json!({"sessionUpdate":"subagent_state_update","subagentSessionId":"agent-1","state":"completed","_meta":{"cursor":{"toolCallId":"task-1","agentId":"agent-1"}}}),
        )?;
    }
    Ok(())
}
/// A generated image: the call names a file name only, and the saved path comes in the request
/// cursor-agent sends right after the completed call.
fn image(id: &Value) -> io::Result<()> {
    let path = env("FAKE_CURSOR_IMAGE_PATH").unwrap_or_default();
    update(
        json!({"sessionUpdate":"tool_call","toolCallId":"image-1","title":"Generate Image: A goat...","kind":"other","status":"pending","rawInput":{"_toolName":"generateImage","description":"A goat","filename":"goat.png"}}),
    )?;
    for status in ["in_progress", "completed"] {
        update(json!({"sessionUpdate":"tool_call_update","toolCallId":"image-1","status":status}))?;
    }
    emit(
        json!({"jsonrpc":"2.0","id":906,"method":"cursor/generate_image","params":{"toolCallId":"image-1","description":"A goat","filePath":path}}),
    )?;
    update(
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"drew it"}}),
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
    let trusted = args.iter().any(|arg| arg == "--trust");
    if trusted && env("FAKE_CURSOR_REJECT_TRUST").is_some() {
        eprintln!("error: unknown option '--trust'");
        std::process::exit(1);
    }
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
    let mut picker = (scenario == "models").then(Picker::new);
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
                if method == "session/load" && env("FAKE_CURSOR_LOST_SESSION").is_some() {
                    emit(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":"Session not found"}}),
                    )?;
                } else if scenario == "auth" {
                    emit(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Authentication required"}}),
                    )?;
                } else if !trusted && env("FAKE_CURSOR_REQUIRE_TRUST").is_some() {
                    emit(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32600,"message":"Workspace Trust Required: this folder is not trusted."}}),
                    )?;
                } else if let Some(picker) = &picker {
                    let mut result =
                        json!({"sessionId":session_id(),"configOptions":picker.options()});
                    if env("FAKE_CURSOR_NO_MODES").is_none() {
                        result["modes"] = json!({"currentModeId":picker.mode,"availableModes":[{"id":"agent","name":"Agent"},{"id":"plan","name":"Plan"},{"id":"ask","name":"Ask"}]});
                    }
                    reply(&id, result)?;
                } else {
                    store_session()?;
                    let modes = if scenario == "ask-mode" {
                        json!([{"id":"agent","name":"Agent"},{"id":"ask","name":"Ask"}])
                    } else {
                        json!([{"id":"agent","name":"Agent"},{"id":"ask","name":"Ask"},{"id":"plan","name":"Plan"}])
                    };
                    reply(
                        &id,
                        json!({"sessionId":session_id(),"modes":{"currentModeId":"agent","availableModes":modes},"configOptions":[{"id":"model","name":"Model","type":"select","currentValue":"test-model","options":[{"value":"test-model","name":"Test model"}]}]}),
                    )?;
                }
            }
            "session/set_config_option" if picker.is_some() => {
                if let Some(picker) = picker.as_mut() {
                    let field = |name: &str| msg["params"][name].as_str().unwrap_or_default();
                    match picker.set(field("configId"), field("value")) {
                        Ok(()) => reply(&id, json!({"configOptions":picker.options()}))?,
                        Err(message) => emit(
                            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":"Invalid params","data":{"message":message}}}),
                        )?,
                    }
                }
            }
            "session/set_mode" => {
                if let Some(picker) = picker.as_mut() {
                    picker.mode = msg["params"]["modeId"].as_str().unwrap_or_default().into();
                }
                reply(&id, json!({}))?
            }
            "session/set_config_option" => reply(&id, json!({}))?,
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
                "background" => background(&id)?,
                "image" => image(&id)?,
                "error-chunk" => {
                    for name in ["FAKE_CURSOR_TEXT_BEFORE", "FAKE_CURSOR_ERROR_TEXT"] {
                        if let Some(text) = env(name) {
                            update(
                                json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}),
                            )?;
                        }
                    }
                    reply(&id, json!({"stopReason":"end_turn"}))?;
                }
                // The CLI's question when `cursor/ask_question` failed (`ask-question-handler.ts`).
                "ask-fallback" => {
                    pending = Some(id);
                    emit(
                        json!({"jsonrpc":"2.0","id":900,"method":"session/request_permission","params":{"sessionId":session_id(),"toolCall":{"toolCallId":"ask-1_q0","title":"Release plan","kind":"other","status":"pending","content":[{"type":"content","content":{"type":"text","text":"Which channel?"}}]},"options":[{"optionId":"nightly","name":"Nightly","kind":"allow_once"},{"optionId":"stable","name":"Stable","kind":"allow_once"},{"optionId":"__ask_question_skip__","name":"Skip","kind":"reject_once"}]}}),
                    )?;
                }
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
