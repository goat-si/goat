//! A fake ACP agent for tests: newline-delimited JSON-RPC on stdio, scenarios chosen by
//! environment variables.
//!
//! Ported from GOAT v1 `apps/server/scripts/acp-mock-agent.ts` (origin/dev 916b5ccc) and its helpers
//! (`acpMockPrompt.ts`, `acpMockNotices.ts`, `acpMockGrokScenarios.ts`, `acp-mock-prompt-crash.ts`,
//! `acp-mock-load-replay.ts`). Variable names are v1's where v1 has the scenario; GOAT 2 additions
//! are marked "(GOAT 2)". v1 spoke ACP v2 through effect-acp; this agent speaks ACP v1 on the wire,
//! which is what the Rust driver negotiates.
//!
//! - `GOAT_ACP_AGENT_VERSION`: `agentInfo.version` (default `0.0.0`).
//! - `GOAT_ACP_MCP_HTTP=1`: advertise `mcpCapabilities.http`.
//! - `GOAT_ACP_MCP_ACP=1` (GOAT 2): advertise `mcpCapabilities.acp`; with `GOAT_ACP_EMIT_MCP_OVER_ACP=1` a prompt runs
//!   `mcp/connect`, `initialize`, `tools/list` and `mcp/disconnect` over ACP and prints `mcp tools: <names>`.
//!   `GOAT_ACP_MCP_CALL_RESULT_PATH=<file>` (GOAT 2) instead makes a `tools/call`, writes what came back to the
//!   file, then waits for `session/cancel`. `GOAT_ACP_MCP_DISCONNECT_TWICE=1` (GOAT 2) disconnects, lists tools
//!   again and disconnects again, printing `mcp disconnect: <a> | <tools> | <b>`.
//! - `GOAT_ACP_AUTH_METHOD_ID=<id>`: advertise an agent auth method; `session/new` answers -32000
//!   until `authenticate` with it.
//! - `GOAT_ACP_SYSTEM_PROMPT=1` (GOAT 2): advertise `sessionCapabilities.systemPrompt`.
//! - `GOAT_ACP_LOAD_SESSION=0` (GOAT 2): do not advertise `loadSession`; `GOAT_ACP_RESUME_SESSION=1`
//!   advertises `sessionCapabilities.resume`.
//! - `GOAT_ACP_SESSION_DELETE=1` (GOAT 2): advertise `sessionCapabilities.delete` and answer `session/delete`.
//!   With `GOAT_ACP_SESSION_DELETE_HANG=<file>` (GOAT 2) it never answers it: it writes `delete` to
//!   the file (a FIFO), keeps the file open and stays alive after stdin closes, until it is killed.
//!   `GOAT_ACP_SESSION_DELETE_CLOSE_STDOUT=1` (GOAT 2) closes its stdout first (stderr stays open).
//! - `GOAT_ACP_EMIT_COMMANDS=1` (GOAT 2): send `available_commands_update` (`/review`) right after `session/new`.
//! - `GOAT_ACP_SESSION_LIST=<n>` (GOAT 2): advertise `sessionCapabilities.list`; `session/list` answers `n`
//!   sessions `s-<i>` in the asked `cwd` with `nextCursor: "agent-2"`, and two sessions `t-<i>` for that cursor.
//! - `GOAT_ACP_REQUEST_LOG_PATH=<file>` (GOAT 2): append every inbound message as a JSON line.
//! - `GOAT_ACP_HOLD_STDIN_AFTER=<method>` with `GOAT_ACP_HOLD_STDIN_RELEASE=<file>` (GOAT 2): after the
//!   first inbound message with this method (its answer still goes out), append `{"hold": true}` to the
//!   request log and read nothing more from stdin until the file exists (a slow reader, so a large
//!   write to it blocks).
//! - `GOAT_ACP_PROMPT_RESPONSE_TEXT`: the reply text (default `hello from mock`).
//! - `GOAT_ACP_EMIT_TOOL_CALLS=1`: `before tool`, an `echo hello` command, `after tool`.
//! - `GOAT_ACP_PERMISSION_REQUEST_COUNT=<n>`: ask permission n times for `cat server/package.json`.
//! - `GOAT_ACP_OMIT_ALLOW_ALWAYS=1`: permission options without `allow_always`.
//! - `GOAT_ACP_EMIT_ELICITATION=1` with `GOAT_ACP_ELICITATION_SCHEMA=<json>`: `elicitation/create`;
//!   `GOAT_ACP_ELICITATION_RESPONSE_LOG_PATH` records the answer.
//! - `GOAT_ACP_EMIT_XAI_ASK_USER_QUESTION=1` (GOAT 2): `_x.ai/ask_user_question` (one question, Red/Blue), the
//!   reply printed as `xai question: <json>`.
//! - `GOAT_ACP_EMIT_XAI_EXIT_PLAN_MODE=1` (GOAT 2): `_x.ai/exit_plan_mode` with `# Plan`, the reply printed as
//!   `xai plan: <json>`.
//! - `GOAT_ACP_EMIT_URL_ELICITATION=1`: a url-mode elicitation.
//! - `GOAT_ACP_URL_ELICITATION_ON_NEW=1` (GOAT 2): `session/new` first sends a url-mode sign-in elicitation and
//!   records the answer in `GOAT_ACP_ELICITATION_RESPONSE_LOG_PATH`, then answers -32000.
//! - `GOAT_ACP_EMIT_NOTICE=1`: the v1 notice list (valid, malformed and blank).
//! - `GOAT_ACP_HANG_PROMPT_FOREVER=1`: `partial before stall`, then wait for `session/cancel`.
//! - `GOAT_ACP_EXIT_ON_CANCEL=1`: exit on `session/cancel` instead of answering.
//! - `GOAT_ACP_IGNORE_CANCEL=1` (GOAT 2): ignore `session/cancel` (a wedged prompt).
//! - `GOAT_ACP_HOLD_STEERS=<file>` (GOAT 2): with `GOAT_ACP_STEERS_WITH_PROMPT=1`, a steer waits unread until the
//!   file exists. `$/cancel_request` for it is answered -32800 (not with `GOAT_ACP_IGNORE_CANCEL=1`).
//! - `GOAT_ACP_FAIL_PROMPT=1`: answer `session/prompt` with an error.
//! - `GOAT_ACP_PROMPT_ERROR=<text>` (GOAT 2): answer `session/prompt` with this error, only the first
//!   `GOAT_ACP_PROMPT_ERROR_COUNT=<n>` of them when set. `GOAT_ACP_PROMPT_ERROR_DETAILS=1` puts the text in
//!   `data.details` of an "Internal error"; any other value but 0 is the message around it.
//!   `GOAT_ACP_PROMPT_ERROR_AFTER_REQUEST=1` asks the client for something first. `GOAT_ACP_PROMPT_ERROR_AFTER=<update>` sends that update first.
//! - `GOAT_ACP_CRASH_PROMPT=1`: exit during the prompt. (GOAT 2) `GOAT_ACP_CRASH_STDERR=<text>` is printed on stderr
//!   first; with `GOAT_ACP_CRASH_STDERR_PARTIAL=1` (GOAT 2) without a newline.
//! - `GOAT_ACP_STDERR_HOLDER=1` (GOAT 2): start a child of the agent that keeps its stderr open and never exits
//!   (it ends with the process group), so the agent's exit does not close stderr.
//! - `GOAT_ACP_FLOOD_STDOUT_BYTE=<0-255>` (GOAT 2): flood with this byte instead of `x`.
//! - `GOAT_ACP_FLOOD_STDOUT=<bytes>` (GOAT 2): print this many `x` on stdout without a newline at start, then
//!   work normally.
//! - `GOAT_ACP_URL_ELICITATION_ONCE_PATH=<file>` (GOAT 2): with `GOAT_ACP_URL_ELICITATION_ON_NEW=1`, only a
//!   `session/new` while this file does not exist asks for the sign-in (and creates it); later ones succeed.
//! - `GOAT_ACP_FLOOD_STDERR=<bytes>` (GOAT 2): print this many `x` on stderr without a newline at start,
//!   then work normally.
//! - `GOAT_ACP_STOP_REASON=<reason>` (GOAT 2): stop reason of a finished prompt.
//! - `GOAT_ACP_EMIT_LOAD_REPLAY=1`: `session/load` replays history before answering.
//! - `GOAT_ACP_STEERS_WITH_PROMPT=1` (GOAT 2): a prompt sent while one runs ends the running one
//!   with `end_turn` and carries on (Antigravity 1.5 behaviour).
//! - `GOAT_ACP_STEER_SCRIPT=<file>` (GOAT 2): with `GOAT_ACP_STEERS_WITH_PROMPT=1`, the steering prompt
//!   plays this script (same steps as `GOAT_ACP_SCRIPT`) after ending the running one, and answers
//!   `end_turn` when no step did, instead of echoing `steered: <text>`.
//! - `GOAT_ACP_EMIT_XAI_PROMPT_COMPLETE_THEN_HANG=1`: send `_x.ai/session/prompt_complete` with
//!   the prompt's `_meta.promptId`, then never answer `session/prompt`. (GOAT 2) `GOAT_ACP_XAI_STOP_REASON`
//!   (default `end_turn`) and `GOAT_ACP_XAI_AGENT_RESULT` set its `stopReason` and `agentResult`.
//! - `GOAT_ACP_STDERR_LINE=<text>` (GOAT 2): print this line on stderr at start.
//! - `GOAT_ACP_STDOUT_LINE=<text>` (GOAT 2): print this non-JSON line on stdout at start.
//! - `GOAT_ACP_SCRIPT=<file>` (GOAT 2): JSON lines the agent plays at the start of every prompt,
//!   for agent-specific traffic recorded from v1's per-agent tests. `$SESSION` in a line is the
//!   prompt's session id. Each line is one step:
//!   `{"update": {..}, "sessionId"?: ".."}` a `session/update` (default: the prompt's session);
//!   `{"notify": "<method>", "params": {..}}` an extension notification;
//!   `{"request": "<method>", "params": {..}, "log"?: "<file>"}` a client request, its answer
//!   appended to `log` and echoed as `<method>: <answer>` in a message chunk (not with
//!   `"silent": true`, which `requestAsync` honours too);
//!   `{"appendFile": "<file>", "lines": [..]}` append JSON lines to a file (an agent's own log);
//!   `{"error": {"code", "message", "data"?}}` answer the prompt with this error and stop;
//!   `{"exit": <code>}` exit the process;
//!   `{"hang": true}` stop and answer only `session/cancel`.
//!
//! Provider probe scenarios (GOAT 2, for `src/probe*.rs`):
//! - `GOAT_ACP_EXIT_AT_START=<code>`: exit with this code before reading stdin (after the stderr line).
//! - `GOAT_ACP_ARGV_LOG_PATH=<file>`: write `{"argv": [...], "patch": <--patch file contents>}` at start.
//! - `GOAT_ACP_ENV_LOG_PATH=<file>` (GOAT 2): write the variables named in `GOAT_ACP_ENV_LOG_NAMES`
//!   (comma separated) as a JSON object at start, `null` for an unset one.
//! - `GOAT_ACP_INITIALIZE_META=<json>`: the `initialize` result's `_meta` (Grok `modelState`).
//! - `GOAT_ACP_AUTH_METHODS=<json>`: the raw `authMethods` (env-var and terminal methods); with
//!   `GOAT_ACP_AUTH_METHOD_ID` unset, `GOAT_ACP_AUTH_REQUIRED=1` makes `session/new` answer -32000.
//! - `GOAT_ACP_LOGOUT=1`: advertise `agentCapabilities.auth.logout`.
//! - `GOAT_ACP_AUTH_STATE_PATH=<file>` (GOAT 2): sign-in kept across processes: `authenticate`
//!   creates the file, `logout` removes it, and `session/new` counts an existing file as signed in.
//! - `GOAT_ACP_AUTH_ENV_VAR=<name>` (GOAT 2): `session/new` counts a non-empty variable `<name>`
//!   as signed in (an env_var sign-in method's key).
//! - `GOAT_ACP_AUTH_NEEDS_ENV=<name>` (GOAT 2): `authenticate` fails as Qwen Code 0.29.0 does
//!   without its key (-32603 "Internal error", the reason in `data.details`, echoing
//!   `OPENAI_BASE_URL` as its baseUrl) unless the variable `<name>` is set and non-empty.
//! - `GOAT_ACP_AUTH_STDERR=<lines>` (GOAT 2): print these lines on stderr when `authenticate`
//!   arrives (Cline 3.0.76's device-code login prints its link there).
//! - `GOAT_ACP_AUTH_HOLD_FIFO=<path>` (GOAT 2): then answer `authenticate` only once the named
//!   pipe was written and closed (the person finished in the browser).
//! - `GOAT_ACP_FAIL_ECHOING=<method>` (GOAT 2): that request (`initialize`, `logout`, ...) fails
//!   with -32603 "Internal error" and `data.details` echoing `OPENAI_BASE_URL` (or the variable
//!   `GOAT_ACP_FAIL_ECHO_VAR` names); with `GOAT_ACP_FAIL_ECHO_ENCODED=1` percent-encoded.
//! - `GOAT_ACP_SESSION_MODELS=<json>`: `models` of the `session/new` answer (ACP session models).
//! - `GOAT_ACP_NO_MODEL_OPTION=1`: no model select among the config options.
//! - `GOAT_ACP_MODEL_VALUES=<a,b,..>` (GOAT 2): the model select's values, the first current at
//!   start (default `mock-default,mock-fast`).
//! - `GOAT_ACP_SET_CONFIG_BARE=1` (GOAT 2): `session/set_config_option` applies the value and
//!   answers `{}` without the options, as a switch that landed without the client seeing it.
//! - `GOAT_ACP_THOUGHT_LEVEL=1`: a `thought_level` option whose levels depend on the current model.
//! - `GOAT_ACP_OMP_THINKING=1`: OMP-style thinking choices that change with the model.
//! - `GOAT_ACP_PROTOCOL_VERSION=<n>` (GOAT 2): the ACP version the mock speaks (default 1);
//!   `initialize` answers the lower of it and the client's offer.
//! - `GOAT_ACP_FORCE_PROTOCOL_VERSION=<n>` (GOAT 2): answer `initialize` with this exact
//!   `protocolVersion` (even if higher than the client's offer, simulating a future-only agent).
//! - `GOAT_ACP_REFUSE_V2=<message>` (GOAT 2): `initialize` offering a version above 1 fails with
//!   -32602 and this message, as an agent that reads another shape for version 2.
//! - `GOAT_ACP_LATE_MODELS=1`: answer `session/new` without config options, then send them in a
//!   `config_option_update`.
//! - `GOAT_ACP_MODES=<json>` (GOAT 2): the reported `availableModes` (`[{"id","name"}]`), the first
//!   current at start (default `ask`, `architect`, `code`).
//! - `GOAT_ACP_MODE_OPTION=1` (GOAT 2): the modes are also a `category: "mode"` select option
//!   `permission_mode`; `session/set_config_option` on it changes the mode.
//! - `GOAT_ACP_MODE_OPTION_MODEL=<model>` (GOAT 2): that option is offered only on this model.
//! - `GOAT_ACP_MOCK_CLI=1`: behave as a provider CLI for `--version` (`GOAT_ACP_MOCK_CLI_VERSION`,
//!   default `mock-cli 1.2.3`; exit `GOAT_ACP_MOCK_CLI_VERSION_EXIT`), `models`
//!   (`GOAT_ACP_MOCK_CLI_MODELS`; `GOAT_ACP_MOCK_CLI_MODELS_2` from the second call, counted in
//!   `GOAT_ACP_MOCK_CLI_LOG_PATH`) and `status --json` (`GOAT_ACP_MOCK_CLI_STATUS`); any other
//!   arguments run the ACP agent. `GOAT_ACP_MOCK_CLI_LOG_PATH` records one line per CLI call.
//! - Antigravity and fx profiles: see `mock_flavors/antigravity_fx.rs`.
//! - `GOAT_ACP_GROK_SCENARIO=<name>` (GOAT 2): xAI Grok flows that end with
//!   `_x.ai/session/prompt_complete` and leave `session/prompt` open, as Grok does (frame shapes from
//!   v1 `xaiAcpExtension.test.ts`): `subagent-hydrate`, `subagent-finished`, `subagent-notice`,
//!   `background`, `wake`, `monitor`, `monitor-persistent`, `hold`, `plan-file`, `tools`.
//! - `GOAT_ACP_GROK_KILL_TASK_SHAPE=<shape>`: v1 `emitGrokKillTaskScenario` (`acpMockGrokScenarios.ts`),
//!   shapes `killed`, `already_exited`, `known_failure`, `output_only`, `variant_only`.
//! - `GOAT_ACP_EMIT_GROK_MONITOR_POST_TURN_POLL=1`: v1's structured Monitor, prompt completion, then a
//!   `TaskOutput` poll that ends it (v1 waits 120 ms before the poll; GOAT 2 sends it at once).
//! - `GOAT_ACP_EMIT_GROK_BACKGROUND_TASK_STARTED=1` / `GOAT_ACP_GROK_BACKGROUND_TASK_COMPLETION=poll`:
//!   v1's `BackgroundTaskStarted` command, optionally polled to completion and finished by a
//!   `turn_completed` on `_x.ai/session/update`.
//! - `GOAT_ACP_GROK_MODELS=1` (GOAT 2 switch for v1's `grokAcpModels`): session setup reports v1's Grok
//!   models (`GOAT_ACP_GROK_MODEL`, default `grok-4.6`, efforts xhigh/high/low; `grok-mock-alt`);
//!   `GOAT_ACP_REJECT_SET_MODEL_META=1` (GOAT 2) answers a `session/set_model` with `_meta` with an
//!   error.
//! - `inspect --json` arguments (GOAT 2): print `GOAT_ACP_GROK_INSPECT_JSON` (default no skills) and
//!   exit, like `grok inspect --json`.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

#[path = "mock_flavors/antigravity_fx.rs"]
mod antigravity_fx;
#[path = "acp_mock_agent/cli.rs"]
mod cli;
#[path = "acp_mock_agent/grok.rs"]
mod grok;
#[path = "acp_mock_agent/handlers.rs"]
mod handlers;
#[path = "acp_mock_agent/prompt.rs"]
mod prompt;
#[path = "acp_mock_agent/script.rs"]
mod script;

pub(crate) fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// `GOAT_ACP_MODEL_VALUES` (GOAT 2), never empty.
pub(crate) fn model_values() -> Vec<String> {
    let values: Vec<String> = env("GOAT_ACP_MODEL_VALUES")
        .unwrap_or_else(|| "mock-default,mock-fast".into())
        .split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect();
    if values.is_empty() {
        vec!["mock-default".into()]
    } else {
        values
    }
}

pub(crate) fn flag(name: &str) -> bool {
    env(name).as_deref() == Some("1")
}

pub(crate) fn append_line(path: &str, line: &str) {
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{line}");
    }
}

/// The `mcpServers` of the latest session/new, load or resume (P2-B discovery tests).
pub(crate) static MCP_SERVERS: Mutex<Option<Value>> = Mutex::new(None);

/// `GOAT_ACP_EMIT_MCP_STDIO=1` (GOAT 2, P2-B): run the stdio `goat` server the client handed the
/// session, as an agent without MCP-over-ACP does, and list its tools over MCP. "" when it fails.
/// Kept directly in `acp_mock_agent.rs` because `scripts/lib/ratchet-windows-spawns.ts` allowlists
/// this exact file path for test-only child spawns.
pub(crate) fn stdio_goat_tools() -> String {
    let servers = MCP_SERVERS.lock().unwrap().clone().unwrap_or(Value::Null);
    let Some(server) = servers
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["name"] == "goat" && s["command"].is_string())
    else {
        return String::new();
    };
    let mut command = std::process::Command::new(server["command"].as_str().unwrap());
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
    let mut stdin = child.stdin.take().unwrap();
    for message in [
        json!({"jsonrpc":"2.0", "id":1, "method":"initialize", "params":{"protocolVersion":"2025-06-18", "capabilities":{}, "clientInfo":{"name":"mock", "version":"0"}}}),
        json!({"jsonrpc":"2.0", "method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0", "id":2, "method":"tools/list"}),
    ] {
        let _ = writeln!(stdin, "{message}");
    }
    let mut names = Vec::new();
    for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines() {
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

pub(crate) struct Agent {
    pub(crate) out: Mutex<std::io::Stdout>,
    next_id: AtomicU64,
    waiting: Mutex<HashMap<u64, Sender<Value>>>,
    pub(crate) authenticated: AtomicBool,
    pub(crate) cancelled: Mutex<HashMap<String, Sender<()>>>,
    /// The running prompt's request id per session (steering ends it).
    pub(crate) running: Mutex<HashMap<String, Value>>,
    /// The request ids `$/cancel_request` named.
    pub(crate) withdrawn: Mutex<Vec<Value>>,
    pub(crate) model: Mutex<String>,
    pub(crate) mode: Mutex<String>,
}

impl Agent {
    pub(crate) fn write(&self, message: Value) {
        let mut out = self.out.lock().unwrap();
        let _ = writeln!(out, "{message}");
        let _ = out.flush();
    }

    pub(crate) fn notify(&self, method: &str, params: Value) {
        self.write(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    pub(crate) fn update(&self, session: &str, update: Value) {
        self.notify(
            "session/update",
            json!({"sessionId": session, "update": update}),
        );
    }

    pub(crate) fn text_chunk(&self, session: &str, text: &str) {
        self.update(
            session,
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}),
        );
    }

    pub(crate) fn user_chunk(&self, session: &str, text: &str) {
        self.update(
            session,
            json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": text}}),
        );
    }

    pub(crate) fn respond(&self, id: &Value, result: Value) {
        self.write(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    pub(crate) fn error(&self, id: &Value, code: i64, message: &str) {
        self.write(
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
        );
    }

    /// Send a request to the client and wait for its result.
    pub(crate) fn request(&self, method: &str, params: Value) -> Value {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1000;
        let (tx, rx) = channel();
        self.waiting.lock().unwrap().insert(id, tx);
        self.write(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        rx.recv().unwrap_or(Value::Null)
    }

    pub(crate) fn model_options(&self) -> Value {
        let model = self.model.lock().unwrap().clone();
        let mut options = Vec::new();
        if flag("GOAT_ACP_MODE_OPTION")
            || env("GOAT_ACP_MODE_OPTION_MODEL").is_some_and(|only| only == model)
        {
            options.push(json!({
                "id": "permission_mode", "name": "Mode", "category": "mode", "type": "select",
                "currentValue": *self.mode.lock().unwrap(),
                "options": mock_modes().iter().map(|m| json!({"value": m["id"], "name": m["name"]})).collect::<Vec<_>>()
            }));
        }
        if !flag("GOAT_ACP_NO_MODEL_OPTION") {
            let values: Vec<Value> = model_values()
                .iter()
                .map(|value| match value.as_str() {
                    "mock-default" => json!({"value": value, "name": "Mock Default"}),
                    "mock-fast" => json!({"value": value, "name": "Mock Fast"}),
                    _ => json!({"value": value, "name": value}),
                })
                .collect();
            options.push(json!({
                "id": "model", "name": "Model", "category": "model", "type": "select",
                "currentValue": model,
                "options": values
            }));
        }
        if flag("GOAT_ACP_THOUGHT_LEVEL") {
            let levels: &[&str] = if model == "mock-fast" {
                &["minimal"]
            } else {
                &["low", "high"]
            };
            options.push(json!({
                "id": "effort", "name": "Effort", "category": "thought_level", "type": "select",
                "currentValue": levels[0],
                "options": levels.iter().map(|l| json!({"value": l, "name": l.to_uppercase()})).collect::<Vec<_>>()
            }));
        }
        if flag("GOAT_ACP_OMP_THINKING") {
            let levels: &[&str] = if model == "gpt" {
                &["low", "high", "xhigh"]
            } else {
                &["low", "high", "claude-only"]
            };
            options.push(json!({
                "id": "thinking", "name": "Thinking", "category": "thought_level", "type": "select",
                "currentValue": "low",
                "options": levels.iter().map(|l| json!({"value": l, "name": l})).collect::<Vec<_>>()
            }));
        }
        Value::Array(options)
    }

    pub(crate) fn modes(&self) -> Value {
        json!({"currentModeId": *self.mode.lock().unwrap(), "availableModes": mock_modes()})
    }
}

/// `GOAT_ACP_MODES`, or the default Ask / Architect / Code.
fn mock_modes() -> Vec<Value> {
    env("GOAT_ACP_MODES")
        .and_then(|raw| serde_json::from_str::<Vec<Value>>(&raw).ok())
        .unwrap_or_else(|| {
            vec![
                json!({"id": "ask", "name": "Ask", "description": "Request permission before making any changes"}),
                json!({"id": "architect", "name": "Architect"}),
                json!({"id": "code", "name": "Code"}),
            ]
        })
}

/// `GOAT_ACP_HOLD_STDIN_AFTER` (GOAT 2): stop reading stdin until the release file exists.
fn hold_stdin() {
    log_inbound(&json!({"hold": true}));
    let Some(release) = env("GOAT_ACP_HOLD_STDIN_RELEASE") else {
        return;
    };
    while !std::path::Path::new(&release).exists() {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn log_inbound(message: &Value) {
    if let Some(path) = env("GOAT_ACP_REQUEST_LOG_PATH") {
        append_line(&path, &message.to_string());
    }
}

fn flood_stream(writer: &mut impl Write, mut left: usize, byte: u8) {
    let block = vec![byte; 64 * 1024];
    while left > 0 {
        let n = left.min(block.len());
        if writer.write_all(&block[..n]).is_err() {
            break;
        }
        left -= n;
    }
    let _ = writer.flush();
}

fn main() {
    // The stderr holder (`GOAT_ACP_STDERR_HOLDER`): keeps the inherited stderr open until killed.
    if flag("GOAT_ACP_PARK") {
        loop {
            std::thread::park();
        }
    }
    if flag("GOAT_ACP_MOCK_CLI") && cli::mock_cli() {
        return;
    }
    // `grok inspect --json` (GOAT 2): the skill catalog for the prompt rewrite.
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--mcp-bridge` (GOAT 2, P2-B): the shipped stdio bridge's code (goat2-acp-mcp-bridge main.rs),
    // so tests can hand this binary to the driver as GOAT's bridge.
    if args == ["--mcp-bridge"] {
        let (Ok(endpoint), Ok(authorization)) = (
            std::env::var("GOAT_ACP_MCP_ENDPOINT"),
            std::env::var("GOAT_ACP_MCP_AUTHORIZATION"),
        ) else {
            std::process::exit(2);
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _ = runtime.block_on(goat2_engine_acp::mcp::run_stdio_bridge(
            endpoint,
            authorization,
            tokio::io::stdin(),
            tokio::io::stdout(),
        ));
        return;
    }
    if antigravity_fx::login(&args) {
        return;
    }
    if args == ["inspect", "--json"] {
        println!(
            "{}",
            env("GOAT_ACP_GROK_INSPECT_JSON").unwrap_or_else(|| "{\"skills\": []}".into())
        );
        return;
    }
    let agent = Arc::new(Agent {
        out: Mutex::new(std::io::stdout()),
        next_id: AtomicU64::new(0),
        waiting: Mutex::new(HashMap::new()),
        authenticated: AtomicBool::new(false),
        cancelled: Mutex::new(HashMap::new()),
        running: Mutex::new(HashMap::new()),
        withdrawn: Mutex::new(Vec::new()),
        model: Mutex::new(model_values().remove(0)),
        mode: Mutex::new(
            mock_modes()
                .first()
                .and_then(|m| m["id"].as_str())
                .unwrap_or("ask")
                .to_owned(),
        ),
    });
    if let Some(line) = env("GOAT_ACP_STDERR_LINE") {
        eprintln!("{line}");
    }
    if flag("GOAT_ACP_STDERR_HOLDER")
        && let Ok(exe) = std::env::current_exe()
    {
        let mut park = std::process::Command::new(exe);
        park.env("GOAT_ACP_PARK", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null());
        let _ = goat2_engine_api::spawn_guard::spawn_locked(|| park.spawn());
    }
    if let Some(bytes) = env("GOAT_ACP_FLOOD_STDERR").and_then(|v| v.parse::<usize>().ok()) {
        let mut err = std::io::stderr().lock();
        flood_stream(&mut err, bytes, b'x');
    }
    if let Some(path) = env("GOAT_ACP_ENV_LOG_PATH") {
        let names = env("GOAT_ACP_ENV_LOG_NAMES").unwrap_or_default();
        let seen: serde_json::Map<String, Value> = names
            .split(',')
            .filter(|n| !n.is_empty())
            .map(|n| {
                (
                    n.to_owned(),
                    std::env::var(n).map_or(Value::Null, Value::from),
                )
            })
            .collect();
        let _ = std::fs::write(path, Value::Object(seen).to_string());
    }
    if let Some(path) = env("GOAT_ACP_ARGV_LOG_PATH") {
        let argv: Vec<String> = std::env::args().skip(1).collect();
        let patch = argv
            .iter()
            .position(|a| a == "--patch")
            .and_then(|i| argv.get(i + 1))
            .and_then(|p| std::fs::read_to_string(p).ok());
        let _ = std::fs::write(path, json!({"argv": argv, "patch": patch}).to_string());
    }
    if let Some(code) = env("GOAT_ACP_EXIT_AT_START") {
        let _ = std::io::stderr().flush();
        std::process::exit(code.parse().unwrap_or(1));
    }
    if let Some(bytes) = env("GOAT_ACP_FLOOD_STDOUT").and_then(|v| v.parse::<usize>().ok()) {
        let mut out = agent.out.lock().unwrap();
        let byte = env("GOAT_ACP_FLOOD_STDOUT_BYTE")
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(b'x');
        flood_stream(&mut *out, bytes, byte);
    }
    if let Some(line) = env("GOAT_ACP_STDOUT_LINE") {
        let mut out = agent.out.lock().unwrap();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
    let stdin = std::io::stdin();
    let mut hold_after = env("GOAT_ACP_HOLD_STDIN_AFTER");
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        log_inbound(&message);
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let hold = hold_after.is_some() && method == hold_after;
        let id = message.get("id").cloned();
        match (method, id) {
            (Some(method), Some(id)) => {
                let agent = Arc::clone(&agent);
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                std::thread::spawn(move || handlers::handle_request(agent, id, method, params));
            }
            (Some(method), None)
                if method == "$/cancel_request" && !flag("GOAT_ACP_IGNORE_CANCEL") =>
            {
                let id = message["params"]["requestId"].clone();
                agent.withdrawn.lock().unwrap().push(id);
            }
            (Some(method), None) if method == "session/cancel" => {
                if flag("GOAT_ACP_EXIT_ON_CANCEL") {
                    std::process::exit(0);
                }
                if flag("GOAT_ACP_IGNORE_CANCEL") {
                    continue;
                }
                let session = message["params"]["sessionId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                if let Some(tx) = agent.cancelled.lock().unwrap().get(&session) {
                    let _ = tx.send(());
                }
            }
            (None, Some(id)) => {
                if let Some(numeric) = id.as_u64()
                    && let Some(tx) = agent.waiting.lock().unwrap().remove(&numeric)
                {
                    let _ = tx.send(
                        message
                            .get("result")
                            .cloned()
                            .unwrap_or_else(|| json!({"error": message.get("error")})),
                    );
                }
            }
            _ => {}
        }
        if hold {
            hold_after = None;
            hold_stdin();
        }
    }
    if env("GOAT_ACP_SESSION_DELETE_HANG").is_some() {
        loop {
            std::thread::park();
        }
    }
}
