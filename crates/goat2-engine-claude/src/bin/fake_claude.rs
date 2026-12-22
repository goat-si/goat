//! `goat2-fake-claude`: a stand-in for the `claude` CLI that replays a recorded session over the
//! stream-json wire, so driver tests never need a real CLI or a login.
//!
//! It reads GOAT v1's own Claude replay transcripts unchanged
//! (`apps/server/src/orchestration-v2/testkit/fixtures/<scenario>/claude_transcript.ndjson`,
//! replayed in v1 by `makeReplayQueryRunner`, `ClaudeAdapterV2.testkit.ts:488-890`) and keeps v1's
//! strict cursor: `emit_inbound` entries are written to stdout in order; an `expect_outbound` entry
//! waits for the driver's next frame and fails the run when it does not match. v1 transcripts are
//! SDK-level, so this binary translates each SDK frame to its wire form:
//!
//! | v1 transcript frame | wire |
//! |---|---|
//! | `query.open` options | argv: `--model`, `--permission-mode`, `--session-id=` / `--resume=` |
//! | `prompt.offer` | stdin `{type:"user",...}` (content and priority compared, uuid mapped) |
//! | `query.interrupt` | stdin control_request `interrupt`, answered with success |
//! | `query.set_model` / `query.set_permission_mode` | stdin control_request, answered with success |
//! | `permission.request` | stdout control_request `can_use_tool` |
//! | `permission.response` | stdin control_response to it (behavior, updatedInput, message, interrupt compared) |
//!
//! `initialize`, `mcp_set_servers` and `keep_alive` are answered whenever they arrive. GOAT 2 adds
//! `emit_wire` (a raw stdout frame), `expect_wire` (a raw stdin frame matched as a subset) and
//! `expect_argv` for wire details v1's SDK-level transcripts do not carry, plus `close_stdin`
//! (close stdin just before answering the named transport request, stdout stays open) and `sleep`.
//! `expect_wire` may answer a control request with `reply` (success), `replyError` (error) or
//! `defer` (no answer yet; a later `reply_deferred` entry answers it with success).
//! `boot` reads stdin until it has answered `initialize` and `mcp_set_servers` (the start
//! handshake), then stops reading; `hold` logs `{kind:"hold"}` and reads nothing until the file
//! named by its `file` appears beside the log (bounded, 30 s), so a test can keep a large write
//! blocked on a full pipe (P0-01.8 send gate tests).
//!
//! Environment: `GOAT2_FAKE_CLAUDE_SCRIPT` (transcript path, required), `GOAT2_FAKE_CLAUDE_LOG`
//! (JSON lines: argv, selected env, cwd, every stdin frame, errors, `done`).

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::process::exit;
use std::time::Duration;

use serde_json::{Value, json};

struct Fake {
    entries: Vec<Value>,
    cursor: usize,
    scenario: String,
    log: Option<std::fs::File>,
    args: Vec<String>,
    stdin: Box<dyn Iterator<Item = std::io::Result<String>>>,
    /// v1 transcript session id -> the id the driver launched with.
    session: Option<(String, String)>,
    /// Recorded prompt uuid -> the driver's prompt uuid (v1 `promptUuidReplacements`).
    uuids: HashMap<String, String>,
    /// can_use_tool requests written and not yet answered.
    open_permissions: Vec<String>,
    next_permission: u64,
    /// A control request whose answer an `expect_wire` entry deferred.
    deferred: Option<Value>,
    /// `mcp_set_servers` per-server errors to report (transcript metadata `mcpErrors`).
    mcp_errors: Value,
    /// `close_stdin` with `exit`: exit instead of answering the named request.
    exit_instead: bool,
    /// `boot`: return from [Self::next_frame] once `mcp_set_servers` is answered.
    until_booted: bool,
}

const LOGGED_ENV: [&str; 16] = [
    "GOAT2_HOST_TOKEN",
    "GOAT2_DATA_DIR",
    "GOAT2_APP_OWNER_ID",
    "GOAT2_FORGE_HELPER_ENTRY",
    "ELECTRON_RUN_AS_NODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CONFIG_DIR",
    "MCP_CONNECTION_NONBLOCKING",
    "NO_PROXY",
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "GOAT_THREAD_ID",
    "CODEX_THREAD_ID",
    "GOAT2_FAKE_CLAUDE_MARKER",
    "CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS",
    "CLAUDE_CODE_TASK_LIST_ID",
];

impl Fake {
    fn log(&mut self, value: Value) {
        if let Some(file) = self.log.as_mut() {
            let _ = writeln!(file, "{value}");
            let _ = file.flush();
        }
    }

    fn fail(&mut self, message: String) -> ! {
        let message = format!(
            "fake-claude {} at cursor {}: {message}",
            self.scenario, self.cursor
        );
        self.log(json!({"kind": "error", "message": message}));
        eprintln!("{message}");
        exit(3);
    }

    fn write(&mut self, frame: &Value) {
        let mut stdout = std::io::stdout().lock();
        if writeln!(stdout, "{frame}").is_err() || stdout.flush().is_err() {
            exit(0);
        }
    }

    fn arg_value(&self, flag: &str) -> Option<String> {
        let equals = format!("{flag}=");
        let mut iter = self.args.iter();
        while let Some(arg) = iter.next() {
            if arg == flag {
                return iter.next().cloned();
            }
            if let Some(value) = arg.strip_prefix(&equals) {
                return Some(value.to_string());
            }
        }
        None
    }

    /// Replace recorded ids with live ones in an outgoing frame.
    fn localize(&self, frame: &Value) -> Value {
        let mut text = frame.to_string();
        if let Some((recorded, live)) = &self.session
            && recorded != live
        {
            text = text.replace(recorded.as_str(), live.as_str());
        }
        for (recorded, live) in &self.uuids {
            text = text.replace(recorded.as_str(), live.as_str());
        }
        serde_json::from_str(&text).unwrap_or_else(|_| frame.clone())
    }

    /// Next stdin frame that needs the script; answers transport frames itself.
    fn next_frame(&mut self) -> Option<Value> {
        self.next_frame_closing(None)
    }

    /// [Self::next_frame]; when `close_before` names a transport request, stdin is closed just
    /// before that request is answered and None is returned.
    fn next_frame_closing(&mut self, close_before: Option<&str>) -> Option<Value> {
        loop {
            let line = match self.stdin.next() {
                Some(Ok(line)) => line,
                _ => return None,
            };
            if line.trim().is_empty() {
                continue;
            }
            let frame: Value = match serde_json::from_str(&line) {
                Ok(frame) => frame,
                Err(error) => self.fail(format!("stdin line is not JSON: {error}")),
            };
            self.log(json!({"kind": "stdin", "frame": frame}));
            let kind = frame.get("type").and_then(Value::as_str).unwrap_or("");
            if kind == "keep_alive" || kind == "control_cancel_request" {
                continue;
            }
            if kind == "control_request" {
                let id = frame["request_id"].as_str().unwrap_or_default().to_string();
                let subtype = frame["request"]["subtype"].as_str();
                let closing = close_before.is_some() && subtype == close_before;
                if closing {
                    self.stdin = Box::new(std::iter::empty());
                    #[cfg(unix)]
                    // SAFETY: closes this process's own stdin; nothing reads fd 0 any more.
                    unsafe {
                        libc::close(0);
                    }
                    #[cfg(windows)]
                    // SAFETY: the fake no longer reads its standard input handle.
                    unsafe {
                        use windows_sys::Win32::Foundation::CloseHandle;
                        use windows_sys::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE};
                        CloseHandle(GetStdHandle(STD_INPUT_HANDLE));
                    }
                    self.log(json!({"kind": "stdin_closed"}));
                }
                match subtype {
                    Some("initialize") => {
                        self.write(&json!({"type": "control_response", "response": {
                        "subtype": "success", "request_id": id, "response": {
                            "commands": [], "agents": [], "output_style": "default",
                            "available_output_styles": ["default"], "models": [], "account": {}
                        }}}));
                        if closing {
                            return None;
                        }
                        continue;
                    }
                    Some("mcp_set_servers") => {
                        let names: Vec<String> = frame["request"]["servers"]
                            .as_object()
                            .map(|s| s.keys().cloned().collect())
                            .unwrap_or_default();
                        if closing && self.exit_instead {
                            self.log(
                                json!({"kind": "exit", "status": "before mcp_set_servers answer"}),
                            );
                            exit(1);
                        }
                        let errors = self.mcp_errors.clone();
                        self.write(&json!({"type": "control_response", "response": {
                            "subtype": "success", "request_id": id,
                            "response": {"added": names, "removed": [], "errors": errors}}}));
                        if closing || std::mem::take(&mut self.until_booted) {
                            return None;
                        }
                        continue;
                    }
                    _ => {}
                }
            }
            return Some(frame);
        }
    }

    fn reply_success(&mut self, frame: &Value, response: Value) {
        let id = frame["request_id"].clone();
        self.write(&json!({"type": "control_response", "response": {
            "subtype": "success", "request_id": id, "response": response}}));
    }

    fn check_open(&mut self, options: &Value) {
        if let Some(model) = options.get("model").and_then(Value::as_str)
            && self.arg_value("--model").as_deref() != Some(model)
        {
            let actual = self.arg_value("--model");
            self.fail(format!("--model {actual:?}, expected {model}"));
        }
        if let Some(mode) = options.get("permissionMode").and_then(Value::as_str)
            && self.arg_value("--permission-mode").as_deref() != Some(mode)
        {
            let actual = self.arg_value("--permission-mode");
            self.fail(format!("--permission-mode {actual:?}, expected {mode}"));
        }
        if options.get("allowDangerouslySkipPermissions") == Some(&json!(true))
            && !self
                .args
                .iter()
                .any(|a| a == "--allow-dangerously-skip-permissions")
        {
            self.fail("missing --allow-dangerously-skip-permissions".into());
        }
        if !self.args.iter().any(|a| a == "--permission-prompt-tool") {
            self.fail("missing --permission-prompt-tool stdio".into());
        }
        // The live id an earlier process of this run launched with (see below).
        let state = std::env::var("GOAT2_FAKE_CLAUDE_LOG")
            .ok()
            .map(|log| format!("{log}.session"));
        if let Some(resume) = options.get("resume").and_then(Value::as_str) {
            let earlier = state
                .as_ref()
                .and_then(|path| std::fs::read_to_string(path).ok());
            match self.arg_value("--resume") {
                Some(actual) if actual == resume => {
                    self.session = Some((resume.to_string(), actual));
                }
                Some(actual) if earlier.as_deref() == Some(actual.as_str()) => {
                    self.session = Some((resume.to_string(), actual));
                }
                actual => self.fail(format!("--resume {actual:?}, expected {resume}")),
            }
        } else if let Some(recorded) = options.get("sessionId").and_then(Value::as_str) {
            match self.arg_value("--session-id") {
                Some(live) => {
                    if let Some(path) = &state {
                        let _ = std::fs::write(path, &live);
                    }
                    self.session = Some((recorded.to_string(), live));
                }
                None => self.fail("missing --session-id".into()),
            }
        }
    }

    fn expect(&mut self, label: &str, expected: &Value) {
        let kind = expected.get("type").and_then(Value::as_str).unwrap_or("");
        if kind == "query.open" {
            let options = expected.get("options").cloned().unwrap_or(Value::Null);
            self.check_open(&options);
            return;
        }
        let Some(actual) = self.next_frame() else {
            self.fail(format!("stdin closed while expecting {label}"));
        };
        let actual_kind = actual.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "prompt.offer" => {
                let want = &expected["message"];
                if actual_kind != "user"
                    || actual["message"]["content"] != want["message"]["content"]
                    || actual.get("priority") != want.get("priority")
                    || !actual["parent_tool_use_id"].is_null()
                {
                    self.fail(format!("{label}: got {actual}, expected {want}"));
                }
                if let (Some(recorded), Some(live)) =
                    (want["uuid"].as_str(), actual["uuid"].as_str())
                {
                    self.uuids.insert(recorded.to_string(), live.to_string());
                }
            }
            "query.interrupt" | "query.set_model" | "query.set_permission_mode" => {
                let subtype = &kind["query.".len()..];
                if actual_kind != "control_request"
                    || actual["request"]["subtype"] != json!(subtype)
                {
                    self.fail(format!("{label}: got {actual}, expected control {subtype}"));
                }
                let response = match subtype {
                    "set_model" => {
                        if actual["request"]["model"] != expected["model"] {
                            self.fail(format!("{label}: got {actual}"));
                        }
                        json!({"model": expected["model"]})
                    }
                    "set_permission_mode" => {
                        if actual["request"]["mode"] != expected["mode"] {
                            self.fail(format!("{label}: got {actual}"));
                        }
                        json!({"mode": expected["mode"]})
                    }
                    _ => {
                        // The CLI withdraws its open permission prompts when a turn stops.
                        let open = std::mem::take(&mut self.open_permissions);
                        for id in open {
                            self.write(
                                &json!({"type": "control_cancel_request", "request_id": id}),
                            );
                        }
                        json!({})
                    }
                };
                self.reply_success(&actual, response);
            }
            "permission.response" => {
                let id = actual["response"]["request_id"]
                    .as_str()
                    .unwrap_or_default();
                if actual_kind != "control_response"
                    || !self.open_permissions.iter().any(|p| p == id)
                {
                    self.fail(format!(
                        "{label}: got {actual}, expected a can_use_tool answer"
                    ));
                }
                self.open_permissions.retain(|p| p != id);
                let got = &actual["response"]["response"];
                let want = &expected["result"];
                for key in ["behavior", "updatedInput", "message", "interrupt"] {
                    if let Some(value) = want.get(key)
                        && got.get(key) != Some(value)
                    {
                        self.fail(format!(
                            "{label}: {key} {:?}, expected {value}",
                            got.get(key)
                        ));
                    }
                }
            }
            _ => self.fail(format!("unknown expected frame type {kind}")),
        }
    }

    fn emit(&mut self, frame: &Value) {
        if frame.get("type").and_then(Value::as_str) == Some("permission.request") {
            self.next_permission += 1;
            let id = format!("fake_perm_{}", self.next_permission);
            let options = &frame["options"];
            let mut request = json!({
                "subtype": "can_use_tool",
                "tool_name": frame["toolName"],
                "input": frame["input"],
                "tool_use_id": options["toolUseID"],
            });
            for (from, to) in [
                ("suggestions", "permission_suggestions"),
                ("blockedPath", "blocked_path"),
                ("decisionReason", "decision_reason"),
                ("title", "title"),
                ("displayName", "display_name"),
                ("description", "description"),
                ("agentID", "agent_id"),
                ("suppressAlwaysAllowRule", "suppress_always_allow_rule"),
            ] {
                if let Some(value) = options.get(from) {
                    request[to] = value.clone();
                }
            }
            self.open_permissions.push(id.clone());
            self.write(&json!({"type": "control_request", "request_id": id, "request": request}));
            return;
        }
        let frame = self.localize(frame);
        self.write(&frame);
    }

    fn drain_to_eof(&mut self) {
        if let Some(frame) = self.next_frame() {
            self.fail(format!(
                "unexpected frame after the transcript ended: {frame}"
            ));
        }
        // Test seam: a fake slow to finish after stdin closes, as one is on a loaded machine.
        if let Some(ms) = std::env::var("GOAT2_FAKE_CLAUDE_DONE_DELAY_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
        {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
        self.log(json!({"kind": "done"}));
        exit(0);
    }

    fn run(&mut self) {
        while self.cursor < self.entries.len() {
            let entry = self.entries[self.cursor].clone();
            let label = entry["label"].as_str().unwrap_or_default().to_string();
            match entry["type"].as_str().unwrap_or("") {
                "transcript_start" => {}
                "emit_inbound" => {
                    if let Some(ms) = entry.get("afterMs").and_then(Value::as_u64) {
                        std::thread::sleep(Duration::from_millis(ms));
                    }
                    self.emit(&entry["frame"]);
                }
                "emit_wire" => {
                    if let Some(ms) = entry.get("afterMs").and_then(Value::as_u64) {
                        std::thread::sleep(Duration::from_millis(ms));
                    }
                    let frame = self.localize(&entry["frame"]);
                    self.write(&frame);
                }
                "expect_outbound" => self.expect(&label, &entry["frame"]),
                "close_stdin" => {
                    self.exit_instead = entry.get("exit") == Some(&json!(true));
                    let before = entry["before"]
                        .as_str()
                        .unwrap_or("mcp_set_servers")
                        .to_string();
                    if let Some(frame) = self.next_frame_closing(Some(&before)) {
                        self.fail(format!("{label}: unexpected frame {frame}"));
                    }
                }
                "sleep" => {
                    let ms = entry["ms"].as_u64().unwrap_or(0);
                    std::thread::sleep(Duration::from_millis(ms));
                }
                "boot" => {
                    self.until_booted = true;
                    if let Some(frame) = self.next_frame() {
                        self.fail(format!("{label}: unexpected frame during boot {frame}"));
                    }
                    if self.until_booted {
                        self.fail(format!("{label}: stdin closed during boot"));
                    }
                }
                "hold" => {
                    let name = entry["file"].as_str().unwrap_or("release").to_string();
                    let Some(dir) = std::env::var_os("GOAT2_FAKE_CLAUDE_LOG")
                        .map(std::path::PathBuf::from)
                        .and_then(|log| log.parent().map(std::path::Path::to_path_buf))
                    else {
                        self.fail(format!("{label}: hold needs GOAT2_FAKE_CLAUDE_LOG"));
                    };
                    self.log(json!({"kind": "hold", "file": name}));
                    let until = std::time::Instant::now() + Duration::from_secs(30);
                    while !dir.join(&name).exists() {
                        if std::time::Instant::now() >= until {
                            self.fail(format!("{label}: {name} was not released within 30 s"));
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    self.log(json!({"kind": "released", "file": name}));
                }
                "close_stdout" => {
                    // The process stays alive with stdin and stderr open.
                    let _ = std::io::stdout().lock().flush();
                    #[cfg(unix)]
                    // SAFETY: closes this process's own stdout; nothing writes to it afterwards.
                    unsafe {
                        libc::close(1);
                    }
                    self.log(json!({"kind": "stdout_closed"}));
                }
                "expect_wire" => {
                    let Some(actual) = self.next_frame() else {
                        self.fail(format!("stdin closed while expecting {label}"));
                    };
                    if !subset(&entry["frame"], &actual) {
                        self.fail(format!(
                            "{label}: got {actual}, expected {}",
                            entry["frame"]
                        ));
                    }
                    if let Some(reply) = entry.get("reply") {
                        self.reply_success(&actual, reply.clone());
                    }
                    if let Some(error) = entry.get("replyError").and_then(Value::as_str) {
                        let id = actual["request_id"].clone();
                        self.write(&json!({"type": "control_response", "response": {
                            "subtype": "error", "request_id": id, "error": error}}));
                    }
                    if entry.get("defer") == Some(&json!(true)) {
                        self.deferred = Some(actual.clone());
                    }
                    if let (Some(recorded), Some(live)) =
                        (entry["recordUuid"].as_str(), actual["uuid"].as_str())
                    {
                        self.uuids.insert(recorded.to_string(), live.to_string());
                    }
                }
                "reply_deferred" => {
                    if let Some(ms) = entry.get("afterMs").and_then(Value::as_u64) {
                        std::thread::sleep(Duration::from_millis(ms));
                    }
                    let Some(frame) = self.deferred.take() else {
                        self.fail(format!("{label}: nothing deferred"));
                    };
                    match entry.get("error").and_then(Value::as_str) {
                        Some(error) => {
                            let id = frame["request_id"].clone();
                            self.write(&json!({"type": "control_response", "response": {
                                "subtype": "error", "request_id": id, "error": error}}));
                        }
                        None => self.reply_success(&frame, json!({})),
                    }
                }
                "expect_argv" => {
                    for word in entry["contains"].as_array().cloned().unwrap_or_default() {
                        let word = word.as_str().unwrap_or_default();
                        if !self.args.iter().any(|a| a == word) {
                            self.fail(format!("argv lacks {word}: {:?}", self.args));
                        }
                    }
                    for word in entry["lacks"].as_array().cloned().unwrap_or_default() {
                        let word = word.as_str().unwrap_or_default();
                        if self.args.iter().any(|a| a.starts_with(word)) {
                            self.fail(format!("argv has {word}: {:?}", self.args));
                        }
                    }
                }
                "runtime_exit" => {
                    self.cursor += 1;
                    let status = entry["status"].as_str().unwrap_or("success");
                    if status == "success" {
                        self.drain_to_eof();
                    }
                    let error = entry["error"].as_str().unwrap_or("runtime exit");
                    eprintln!("{error}");
                    self.log(json!({"kind": "exit", "status": status}));
                    exit(1);
                }
                other => self.fail(format!("unknown entry type {other}")),
            }
            self.cursor += 1;
        }
        self.drain_to_eof();
    }
}

/// `expected` is contained in `actual` (objects by key, arrays element-wise, scalars equal).
fn subset(expected: &Value, actual: &Value) -> bool {
    match (expected, actual) {
        (Value::Object(want), Value::Object(got)) => want
            .iter()
            .all(|(key, value)| got.get(key).is_some_and(|g| subset(value, g))),
        (Value::Array(want), Value::Array(got)) => {
            want.len() == got.len() && want.iter().zip(got).all(|(w, g)| subset(w, g))
        }
        _ => expected == actual,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--version` answers before any replay (the driver reads it before a capped process opens);
    // GOAT2_FAKE_CLAUDE_VERSION plays an older CLI.
    if args.first().map(String::as_str) == Some("--version") {
        if let Some(file) = std::env::var_os("GOAT2_FAKE_VERSION_COUNT")
            && OpenOptions::new()
                .create(true)
                .append(true)
                .open(file)
                .and_then(|mut out| out.write_all(b"1"))
                .is_err()
        {
            eprintln!("could not record version probe");
            exit(2);
        }
        if let Ok(stderr_version) = std::env::var("GOAT2_FAKE_CLAUDE_VERSION_STDERR") {
            eprintln!("{stderr_version} (Claude Code)");
        } else if std::env::var("GOAT2_FAKE_CLAUDE_VERSION_EMPTY").is_ok() {
            // Intentionally emit nothing on stdout or stderr.
        } else {
            let version =
                std::env::var("GOAT2_FAKE_CLAUDE_VERSION").unwrap_or_else(|_| "2.1.355".into());
            println!("{version} (Claude Code)");
        }
        exit(0);
    }
    let log = std::env::var_os("GOAT2_FAKE_CLAUDE_LOG")
        .and_then(|path| OpenOptions::new().create(true).append(true).open(path).ok());
    let Some(script) = std::env::var_os("GOAT2_FAKE_CLAUDE_SCRIPT") else {
        // `--version` and `auth status` for probe tests.
        if args.first().map(String::as_str) == Some("--version") {
            println!("2.1.355 (Claude Code)");
            exit(0);
        }
        if args.first().map(String::as_str) == Some("auth") {
            let marker = std::env::var_os("CLAUDE_CONFIG_DIR")
                .map(|dir| std::path::Path::new(&dir).join("goat2-fake-signed-in"));
            if args.get(1).map(String::as_str) == Some("login") {
                fake_login(marker);
            }
            if args.get(1).map(String::as_str) == Some("logout") {
                if let Some(marker) = marker {
                    let _ = std::fs::remove_file(marker);
                }
                exit(0);
            }
            // Signed in by env, or (per-instance homes) by a marker file in CLAUDE_CONFIG_DIR.
            let logged_in = if std::env::var_os("FAKE_CLAUDE_CHECK_HOST_ENV").is_some() {
                [
                    "GOAT2_HOST_TOKEN",
                    "GOAT2_PASSKEY_BRIDGE_TOKEN",
                    "GOAT2_PASSKEY_BRIDGE_SOCKET",
                    "GOAT2_PASSKEY_HELPER",
                    "GOAT2_DATA_DIR",
                    "GOAT2_APP_OWNER_ID",
                    "GOAT2_FORGE_HELPER_ENTRY",
                    "ELECTRON_RUN_AS_NODE",
                    "GOAT_THREAD_ID",
                ]
                .iter()
                .all(|name| std::env::var_os(name).is_none())
            } else {
                std::env::var("GOAT2_FAKE_CLAUDE_LOGGED_IN").is_ok()
                    || std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|dir| {
                        std::path::Path::new(&dir)
                            .join("goat2-fake-signed-in")
                            .exists()
                    })
            };
            println!(
                "{}",
                json!({"loggedIn": logged_in, "authMethod": if logged_in {"claude.ai"} else {"none"}, "apiProvider": "firstParty"})
            );
            exit(0);
        }
        eprintln!("GOAT2_FAKE_CLAUDE_SCRIPT is not set");
        exit(2);
    };
    let text = std::fs::read_to_string(&script).unwrap_or_else(|error| {
        eprintln!("cannot read {}: {error}", script.to_string_lossy());
        exit(2);
    });
    let entries: Vec<Value> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|error| {
                eprintln!("bad transcript line: {error}");
                exit(2);
            })
        })
        .collect();
    // A transcript can span processes (v1 multi_turn_restart): each runtime_exit ends one. A
    // resumed launch replays the first segment that opens with `resume`, a new one the first other.
    let args_now: Vec<String> = std::env::args().skip(1).collect();
    let resuming = args_now.iter().any(|a| a.starts_with("--resume="));
    let head: Vec<Value> = entries
        .iter()
        .take_while(|e| e["type"] != "expect_outbound")
        .cloned()
        .collect();
    let mut segments: Vec<Vec<Value>> = vec![Vec::new()];
    for entry in entries.iter().skip(head.len()) {
        if let Some(segment) = segments.last_mut() {
            segment.push(entry.clone());
        }
        if entry["type"] == "runtime_exit" {
            segments.push(Vec::new());
        }
    }
    segments.retain(|s| !s.is_empty());
    let chosen = std::env::var("GOAT2_FAKE_CLAUDE_SEGMENT")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .or_else(|| {
            segments.iter().position(|segment| {
                let opens_resume = segment
                    .iter()
                    .find(|e| e["frame"]["type"] == "query.open")
                    .is_some_and(|e| e["frame"]["options"].get("resume").is_some());
                opens_resume == resuming
            })
        })
        .unwrap_or(0);
    let mut entries = head;
    entries.extend(segments.into_iter().nth(chosen).unwrap_or_default());
    let scenario = entries
        .first()
        .and_then(|e| e["scenario"].as_str())
        .unwrap_or("transcript")
        .to_string();
    let stdin = BufReader::new(std::io::stdin()).lines();
    let mut fake = Fake {
        entries,
        cursor: 0,
        scenario,
        log,
        args,
        stdin: Box::new(stdin),
        session: None,
        uuids: HashMap::new(),
        open_permissions: Vec::new(),
        next_permission: 0,
        deferred: None,
        mcp_errors: json!({}),
        exit_instead: false,
        until_booted: false,
    };
    if let Some(errors) = fake
        .entries
        .first()
        .and_then(|e| e["metadata"].get("mcpErrors"))
        .cloned()
    {
        fake.mcp_errors = errors;
    }
    let env: serde_json::Map<String, Value> = LOGGED_ENV
        .iter()
        .filter_map(|key| std::env::var(key).ok().map(|v| (key.to_string(), json!(v))))
        .collect();
    let cwd = std::env::current_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_default();
    let args = fake.args.clone();
    fake.log(json!({"kind": "start", "args": args, "env": env, "cwd": cwd}));
    fake.run();
}

/// The one-click sign-in URL the fake hands `BROWSER` (Claude Code 2.1.288: the browser is sent
/// to a `localhost` callback, so approving finishes the login).
pub const FAKE_LOGIN_BROWSER_URL: &str = "https://claude.com/cai/oauth/authorize?code=true&client_id=fake-client&response_type=code&redirect_uri=http%3A%2F%2Flocalhost%3A54545%2Fcallback&code_challenge=fake-challenge&code_challenge_method=S256&state=fake-state";
/// The manual sign-in URL the fake prints (its page shows a code to paste into the terminal).
pub const FAKE_LOGIN_PRINTED_URL: &str = "https://claude.com/cai/oauth/authorize?code=true&client_id=fake-client&response_type=code&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback&code_challenge=fake-challenge&code_challenge_method=S256&state=fake-state";

/// `claude auth login` stand-in, shaped like Claude Code 2.1.288: needs a terminal, runs
/// `BROWSER` with the one-click URL (unless `GOAT2_FAKE_CLAUDE_NO_BROWSER` is set), prints the
/// manual URL as an OSC 8 hyperlink and a prompt, reports the terminal width, and signs the Claude
/// home in (a marker file) only for `good-code`.
fn fake_login(marker: Option<std::path::PathBuf>) -> ! {
    use std::io::{BufRead, IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        eprintln!("not a terminal");
        exit(3);
    }
    // Claude Code reads the terminal in raw mode: what the person types is not echoed.
    #[cfg(windows)]
    fake_console::no_echo();
    let mut out = std::io::stdout();
    // GOAT2_FAKE_CLAUDE_ECHO: a console in cooked mode, which echoes the typed line; no link first.
    let echo = std::env::var_os("GOAT2_FAKE_CLAUDE_ECHO").is_some();
    if echo {
        let _ = write!(out, "Paste code here if prompted > ");
        let _ = out.flush();
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        let _ = write!(
            out,
            "{}\r\ncols={}\r\nInvalid code\r\n",
            line.trim_end(),
            terminal_cols()
        );
        let _ = out.flush();
        exit(1);
    }
    let _ = write!(out, "Opening browser to sign in\u{2026}\r\n");
    let _ = out.flush();
    if std::env::var_os("GOAT2_FAKE_CLAUDE_NO_BROWSER").is_none()
        && let Some(browser) = std::env::var_os("BROWSER")
    {
        open_browser(&browser.to_string_lossy(), FAKE_LOGIN_BROWSER_URL);
    }
    let _ = write!(
        out,
        "If the browser didn't open, visit: \x1b]8;;{FAKE_LOGIN_PRINTED_URL}\x07{FAKE_LOGIN_PRINTED_URL}\x1b]8;;\x07\r\nPaste code here if prompted > "
    );
    let _ = out.flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    let _ = write!(out, "\r\ncols={}\r\n", terminal_cols());
    if line.trim() == "good-code" {
        if let Some(marker) = marker {
            let _ = std::fs::write(marker, "");
        }
        let _ = write!(out, "Login successful.\r\n");
        let _ = out.flush();
        exit(0);
    }
    let _ = write!(out, "Invalid code\r\n");
    let _ = out.flush();
    exit(1);
}

/// Runs `BROWSER` the way Claude Code does: on Unix the value is the program and the URL its one
/// argument; on Windows the value may be a quoted program followed by arguments.
fn open_browser(browser: &str, url: &str) {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    #[cfg(unix)]
    let mut command = {
        let mut command = std::process::Command::new(browser);
        command.arg(url);
        command
    };
    #[cfg(not(unix))]
    let mut command = {
        let mut words = split_command(browser).into_iter();
        let Some(program) = words.next() else {
            return;
        };
        let mut command = std::process::Command::new(program);
        command.args(words).arg(url.replace('"', "%22"));
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .no_console_window();
    // Claude Code waits for its browser command; the spawn runs under the host's spawn lock.
    if let Ok(mut child) = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()) {
        let _ = child.wait();
    }
}

/// Words of a command line: whitespace separates them, double quotes group them.
#[cfg(not(unix))]
fn split_command(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in text.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    words.push(std::mem::take(&mut word));
                    any = false;
                }
            }
            c => {
                word.push(c);
                any = true;
            }
        }
    }
    if any {
        words.push(word);
    }
    words
}

#[cfg(unix)]
fn terminal_cols() -> u16 {
    // SAFETY: TIOCGWINSZ on the process's own standard input.
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    unsafe { libc::ioctl(0, libc::TIOCGWINSZ as _, &mut size) };
    size.ws_col
}

#[cfg(windows)]
fn terminal_cols() -> u16 {
    fake_console::cols()
}

#[cfg(not(any(unix, windows)))]
fn terminal_cols() -> u16 {
    0
}

#[cfg(windows)]
mod fake_console {
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT, GetConsoleMode, GetConsoleScreenBufferInfo,
        GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode,
    };

    pub fn no_echo() {
        // SAFETY: console mode calls on the process's own standard input handle.
        unsafe {
            let input = GetStdHandle(STD_INPUT_HANDLE);
            let mut mode = 0u32;
            if GetConsoleMode(input, &mut mode) != 0 {
                SetConsoleMode(input, mode & !ENABLE_ECHO_INPUT);
            }
        }
    }

    pub fn cols() -> u16 {
        // SAFETY: an out-parameter on the stack and the process's own standard output handle.
        unsafe {
            let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
            if GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut info) == 0 {
                return 0;
            }
            info.dwSize.X.max(0) as u16
        }
    }
}
