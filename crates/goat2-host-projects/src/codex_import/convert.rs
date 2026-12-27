//! Codex session records to finished GOAT 2 runs (#7315). No files and no store here.
//!
//! One Codex turn becomes one run. Codex wrote a turn's content in up to three forms over time:
//! finished items (`event_msg/item_completed`), older message events (`user_message`,
//! `agent_message`, ...) and the raw model messages (`response_item`). A turn uses the first form
//! that holds a message, because the others repeat it. Raw user messages also hold context Codex
//! added itself, which is left out.

use std::collections::HashSet;

use goat2_contracts::{
    CreationSource, InputAccepted, InputId, InputMode, InputSource, RunId, RunOutcome, ThreadId,
    TurnItem, TurnItemBody,
};
use goat2_host_store::history_import::{Clock, INPUT_TEXT_MAX_BYTES, RunPlan, clamp_bytes};
use serde_json::{Map, Value, json};

/// Bytes of a command's or tool's output kept, from its end.
const OUTPUT_MAX_BYTES: usize = 256 * 1024;
/// Most files one change lists.
const CHANGED_FILES_MAX: usize = 200;

/// Starts of text Codex puts in a user message itself.
const INJECTED: [&str; 15] = [
    "<environment_context",
    "<user_instructions",
    "<permissions",
    "<collaboration_mode",
    "<turn_aborted",
    "<subagent_notification",
    "<recommended_plugins",
    "<skill",
    "<hook_prompt",
    "<codex_internal_context",
    "<apps_instructions",
    "<plugins_instructions",
    "<model_switch",
    // A shell command the person ran; Codex does not count it as a turn.
    "<user_shell_command",
    "# AGENTS.md instructions",
];

fn str_of<'v>(value: &'v Value, key: &str) -> Option<&'v str> {
    value.get(key).and_then(Value::as_str)
}

fn nonempty(text: Option<&str>) -> Option<&str> {
    text.filter(|t| !t.trim().is_empty())
}

/// The end of `text`, at most [OUTPUT_MAX_BYTES].
fn tail(text: &str) -> &str {
    let mut start = text.len().saturating_sub(OUTPUT_MAX_BYTES);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// The text parts of a message. An image reads as a short mark, since its file is not copied.
fn content_text(content: Option<&Value>) -> String {
    let parts: Vec<&str> = content
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|part| match str_of(part, "type") {
            Some(kind) if kind.contains("image") => Some("[image]"),
            _ => nonempty(str_of(part, "text")),
        })
        .collect();
    parts.join("\n")
}

/// What a person wrote in a raw user message.
fn raw_user_text(payload: &Value) -> String {
    let kinds = payload
        .get("internal_chat_message_metadata_passthrough")
        .and_then(|m| m.get("content_item_kinds"))
        .and_then(Value::as_array);
    let parts: Vec<&str> = payload
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(index, _)| {
            kinds.is_none_or(|kinds| {
                kinds
                    .get(*index)
                    .and_then(Value::as_str)
                    .is_some_and(|kind| kind.starts_with("user."))
            })
        })
        .filter_map(|(_, part)| nonempty(str_of(part, "text")))
        .filter(|text| {
            !INJECTED
                .iter()
                .any(|start| text.trim_start().starts_with(start))
        })
        .collect();
    parts.join("\n")
}

/// A shell command as a person would type it.
fn command_text(command: Option<&Value>) -> String {
    match command {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => {
            let parts: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
            match parts.as_slice() {
                [_, flag, script] if matches!(*flag, "-c" | "-lc") => (*script).to_owned(),
                _ => parts.join(" "),
            }
        }
        _ => String::new(),
    }
}

/// Added and removed lines of a unified diff.
fn diff_counts(diff: &str) -> (u32, u32) {
    let count = |mark: char, header: &str| {
        let lines = diff
            .lines()
            .filter(|l| l.starts_with(mark) && !l.starts_with(header))
            .count();
        u32::try_from(lines).unwrap_or(u32::MAX)
    };
    (count('+', "+++"), count('-', "---"))
}

/// An item body as GOAT 2 writes it on the wire, without the fields every item has.
type Body = Map<String, Value>;

fn body(kind: &str, fields: Value) -> Body {
    let mut out = match fields {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    out.retain(|_, value| !value.is_null());
    out.insert("type".into(), json!(kind));
    out
}

fn assistant(text: &str, phase: Option<&str>) -> Option<Body> {
    let phase = phase.filter(|p| matches!(*p, "commentary" | "final_answer"));
    nonempty(Some(text)).map(|text| {
        body(
            "assistant_message",
            json!({"text": text, "phase": phase, "streaming": false}),
        )
    })
}

fn user(text: &str) -> Option<Body> {
    nonempty(Some(text)).map(|text| body("user_message", json!({"text": text})))
}

fn reasoning(text: &str) -> Option<Body> {
    nonempty(Some(text)).map(|text| body("reasoning", json!({"text": text, "streaming": false})))
}

fn command(payload: &Value) -> Option<Body> {
    let input = command_text(payload.get("command"));
    let output = nonempty(str_of(payload, "aggregated_output"))
        .or_else(|| nonempty(str_of(payload, "formatted_output")))
        .or_else(|| nonempty(str_of(payload, "stdout")))
        .or_else(|| nonempty(str_of(payload, "stderr")))
        .unwrap_or_default();
    let exit = payload
        .get("exit_code")
        .and_then(Value::as_i64)
        .and_then(|code| i32::try_from(code).ok());
    (!input.trim().is_empty()).then(|| {
        body(
            "command_execution",
            json!({"input": input, "output": tail(output), "exitCode": exit}),
        )
    })
}

fn file_changes(changes: Option<&Value>) -> Vec<Body> {
    changes
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .take(CHANGED_FILES_MAX)
        .map(|(path, change)| {
            let diff = str_of(change, "unified_diff").map(tail);
            let (added, removed) = diff.map(diff_counts).unzip();
            let operation = str_of(change, "type").unwrap_or("update");
            let moved = str_of(change, "move_path");
            body(
                "file_change",
                json!({
                    "fileName": moved.unwrap_or(path),
                    "additions": added, "deletions": removed, "diffStr": diff,
                    "changes": [{"operation": operation, "path": moved.unwrap_or(path)}],
                }),
            )
        })
        .collect()
}

fn tool(name: String, input: Option<&Value>, output: Option<&Value>) -> Body {
    let output = output.filter(|o| !o.is_null()).map(|output| {
        let text = match output {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        if text.len() > OUTPUT_MAX_BYTES {
            json!(tail(&text))
        } else {
            output.clone()
        }
    });
    let mut out = body("dynamic_tool", json!({"toolName": name, "output": output}));
    out.insert("input".into(), input.cloned().unwrap_or(Value::Null));
    out
}

fn mcp_tool(call: &Value, result: Option<&Value>) -> Body {
    let name = [str_of(call, "server"), str_of(call, "tool")]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(".");
    tool(name, call.get("arguments"), result)
}

fn web_search(payload: &Value) -> Option<Body> {
    let mut patterns: Vec<&str> = nonempty(str_of(payload, "query")).into_iter().collect();
    if patterns.is_empty() {
        patterns = payload
            .get("action")
            .and_then(|a| a.get("queries"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
    }
    (!patterns.is_empty()).then(|| body("web_search", json!({"patterns": patterns})))
}

fn compaction() -> Body {
    body("compaction", json!({"driver": "codex"}))
}

/// A finished item in Codex's newer form.
fn finished_item(item: &Value) -> Vec<Body> {
    let one = |body: Option<Body>| body.into_iter().collect();
    match str_of(item, "type") {
        Some("UserMessage") => one(user(&content_text(item.get("content")))),
        Some("AgentMessage") => one(assistant(
            &content_text(item.get("content")),
            str_of(item, "phase"),
        )),
        Some("Reasoning") => {
            let text: Vec<&str> = item
                .get("summary_text")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            one(reasoning(&text.join("\n\n")))
        }
        Some("CommandExecution") => one(command(item)),
        Some("FileChange") => file_changes(item.get("changes")),
        Some("McpToolCall") => vec![mcp_tool(item, item.get("result"))],
        Some("WebSearch") => one(web_search(item)),
        Some("ContextCompaction") => vec![compaction()],
        Some("CollabAgentToolCall") => vec![tool(
            str_of(item, "tool").unwrap_or("agent").to_owned(),
            item.get("prompt"),
            None,
        )],
        _ => Vec::new(),
    }
}

/// An older message event.
fn message_event(kind: &str, payload: &Value) -> Vec<Body> {
    let one = |body: Option<Body>| body.into_iter().collect();
    let text = |key: &str| str_of(payload, key).unwrap_or_default();
    match kind {
        "user_message" => one(user(text("message"))),
        "agent_message" => one(assistant(text("message"), str_of(payload, "phase"))),
        "agent_reasoning" => one(reasoning(text("text"))),
        "exec_command_end" => one(command(payload)),
        "patch_apply_end" => file_changes(payload.get("changes")),
        "web_search_end" => one(web_search(payload)),
        "mcp_tool_call_end" => {
            let call = payload.get("invocation").unwrap_or(&Value::Null);
            vec![mcp_tool(call, payload.get("result"))]
        }
        "context_compacted" => vec![compaction()],
        _ => Vec::new(),
    }
}

/// Whether the person took turns back here. Codex keeps their lines.
pub fn takes_back(record: &Value) -> bool {
    str_of(record, "type") == Some("event_msg")
        && record.get("payload").and_then(|p| str_of(p, "type")) == Some("thread_rolled_back")
}

/// Items of one form, in order, each with its time.
#[derive(Default)]
struct Form(Vec<(String, Body)>);

impl Form {
    fn has_message(&self) -> bool {
        self.0.iter().any(|(_, body)| {
            matches!(
                body.get("type").and_then(Value::as_str),
                Some("user_message" | "assistant_message")
            )
        })
    }
}

struct Turn {
    /// It holds a message of the person, one without text (only images) too.
    asked: bool,
    /// Codex's own turn id, when the turn began with one.
    id: Option<String>,
    started_at: String,
    last_at: String,
    items: Form,
    events: Form,
    raw: Form,
}

/// Turns session records into runs, one record at a time.
pub struct Converter {
    thread: ThreadId,
    clock: Clock,
    turn: Option<Turn>,
    /// Codex's turn ids that already named a run.
    turn_ids: HashSet<String>,
    /// Ended turns that were not taken back: the run each made, if any, and whether the person asked.
    ended: Vec<(Option<u32>, bool)>,
    /// Runs, counted from 1, that the person took back.
    pub taken_back: HashSet<u32>,
    runs: u32,
    next_item: u32,
    /// The model of the last turn.
    pub model: Option<String>,
    /// Lines and items without a GOAT 2 form.
    pub skipped: u32,
}

impl Converter {
    pub fn new(thread: ThreadId, clock: Clock) -> Self {
        Self {
            thread,
            clock,
            turn: None,
            turn_ids: HashSet::new(),
            ended: Vec::new(),
            taken_back: HashSet::new(),
            runs: 0,
            next_item: 0,
            model: None,
            skipped: 0,
        }
    }

    /// A time for a line after the last run.
    pub fn time(&mut self, at: &str) -> String {
        self.clock.at(&[Some(at)])
    }

    /// Whether a turn has begun and not ended.
    pub fn in_turn(&self) -> bool {
        self.turn.is_some()
    }

    /// Follow turns and the model only, without keeping what a turn holds.
    pub fn mark(&mut self, record: &Value) {
        let payload = record.get("payload").unwrap_or(&Value::Null);
        match (str_of(record, "type"), str_of(payload, "type")) {
            (Some("turn_context"), _) => {
                self.record(record);
            }
            (Some("event_msg"), Some("task_started")) => {
                self.turn = None;
                self.open(str_of(payload, "turn_id"), "");
            }
            (Some("event_msg"), Some("task_complete" | "turn_aborted")) => self.turn = None,
            _ => {}
        }
    }

    /// The person's first message, when `record` holds it.
    pub fn first_user_text(&mut self, record: &Value) -> Option<String> {
        self.record(record);
        let turn = self.turn.as_ref()?;
        [&turn.items, &turn.events, &turn.raw]
            .into_iter()
            .flat_map(|form| &form.0)
            .find(|(_, body)| body.get("type").and_then(Value::as_str) == Some("user_message"))
            .and_then(|(_, body)| body.get("text").and_then(Value::as_str))
            .map(str::to_owned)
    }

    /// Take one record. A run comes back when this record ended a turn.
    pub fn record(&mut self, record: &Value) -> Option<RunPlan> {
        let at = str_of(record, "timestamp").unwrap_or_default();
        let payload = record.get("payload").unwrap_or(&Value::Null);
        let kind = str_of(payload, "type").unwrap_or_default();
        match str_of(record, "type") {
            Some("turn_context") => {
                if let Some(model) = nonempty(str_of(payload, "model")) {
                    self.model = Some(model.to_owned());
                }
                None
            }
            Some("event_msg") => self.event(kind, payload, at),
            Some("response_item") if kind == "message" => {
                let body = match str_of(payload, "role") {
                    Some("user") => user(&raw_user_text(payload)),
                    Some("assistant") => assistant(
                        &content_text(payload.get("content")),
                        str_of(payload, "phase"),
                    ),
                    _ => None,
                };
                if let Some(body) = body {
                    self.open(None, at).raw.0.push((at.to_owned(), body));
                }
                None
            }
            _ => None,
        }
    }

    fn event(&mut self, kind: &str, payload: &Value, at: &str) -> Option<RunPlan> {
        let turn_id = str_of(payload, "turn_id");
        match kind {
            "task_started" => {
                // A turn Codex never finished: it stopped there.
                let unfinished = self.end(at, RunOutcome::Interrupted);
                self.open(turn_id, at);
                unfinished
            }
            "task_complete" => {
                let failed = payload.get("error").is_some_and(|e| !e.is_null());
                self.end(
                    at,
                    if failed {
                        RunOutcome::Failed
                    } else {
                        RunOutcome::Completed
                    },
                )
            }
            "turn_aborted" => self.end(at, RunOutcome::Interrupted),
            // It names turns before it, so an open one ends here.
            "thread_rolled_back" => {
                let marked = self.turn.as_ref().is_some_and(|turn| turn.id.is_some());
                let ended = self.end(
                    at,
                    if marked {
                        RunOutcome::Interrupted
                    } else {
                        RunOutcome::Completed
                    },
                );
                let mut turns = payload
                    .get("num_turns")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                while turns > 0
                    && let Some((run, asked)) = self.ended.pop()
                {
                    self.taken_back.extend(run);
                    turns -= u64::from(asked);
                }
                ended
            }
            "item_completed" => {
                let item = payload.get("item").unwrap_or(&Value::Null);
                if str_of(item, "type") == Some("UserMessage") {
                    self.open(turn_id, at).asked = true;
                }
                let bodies = finished_item(item);
                if bodies.is_empty() {
                    self.skipped = self.skipped.saturating_add(1);
                } else {
                    let turn = self.open(turn_id, at);
                    turn.items
                        .0
                        .extend(bodies.into_iter().map(|body| (at.to_owned(), body)));
                }
                None
            }
            _ => {
                let bodies = message_event(kind, payload);
                let asks = kind == "user_message";
                if bodies.is_empty() && !asks {
                    return None;
                }
                // Files from before turns were marked: each message of the person starts one.
                let answered = |turn: &Turn| turn.id.is_none() && turn.events.has_message();
                let ended = if asks && self.turn.as_ref().is_some_and(answered) {
                    self.end(at, RunOutcome::Completed)
                } else {
                    None
                };
                let turn = self.open(None, at);
                turn.asked |= asks;
                turn.events
                    .0
                    .extend(bodies.into_iter().map(|body| (at.to_owned(), body)));
                ended
            }
        }
    }

    fn open(&mut self, id: Option<&str>, at: &str) -> &mut Turn {
        let turn = self.turn.get_or_insert_with(|| Turn {
            asked: false,
            id: id.map(str::to_owned),
            started_at: at.to_owned(),
            last_at: String::new(),
            items: Form::default(),
            events: Form::default(),
            raw: Form::default(),
        });
        turn.last_at = at.to_owned();
        turn
    }

    /// End the open turn at the end of the file. A turn that was marked as begun never finished.
    pub fn finish(&mut self) -> Option<RunPlan> {
        let turn = self.turn.as_ref()?;
        let outcome = if turn.id.is_some() {
            RunOutcome::Interrupted
        } else {
            RunOutcome::Completed
        };
        let at = turn.last_at.clone();
        self.end(&at, outcome)
    }

    fn end(&mut self, at: &str, outcome: RunOutcome) -> Option<RunPlan> {
        let turn = self.turn.take()?;
        let raw_user = |(_, body): &(String, Body)| {
            body.get("type").and_then(Value::as_str) == Some("user_message")
        };
        let asked = turn.asked || turn.raw.0.iter().any(raw_user);
        let form = [turn.items, turn.events, turn.raw]
            .into_iter()
            .find(Form::has_message);
        (self.ended).push((form.is_some().then_some(self.runs + 1), asked));
        let form = form?;
        self.runs += 1;
        // A file may name one turn twice. Two runs never share an id.
        let own = (turn.id).filter(|id| self.turn_ids.insert(id.clone()));
        let run_id = RunId::new(match own {
            Some(id) => format!("codex-{id}"),
            None => format!("codex-turn-{}", self.runs),
        });
        let start_at = self.clock.at(&[Some(&turn.started_at)]);
        let mut input = None;
        let mut items = Vec::new();
        for (item_at, body) in form.0 {
            let text = body.get("text").and_then(Value::as_str);
            let is_user = body.get("type").and_then(Value::as_str) == Some("user_message");
            if is_user && input.is_none() && items.is_empty() {
                let (accepted, cut) = self.input(text.unwrap_or_default());
                input = Some(accepted);
                if !cut {
                    continue;
                }
            }
            let item_at = self.clock.at(&[Some(&item_at)]);
            match self.item(&run_id, body, &item_at) {
                Some(item) => items.push((item_at, item)),
                None => self.skipped = self.skipped.saturating_add(1),
            }
        }
        Some(RunPlan {
            run_id,
            start_at,
            input,
            items,
            finish_at: self.clock.at(&[Some(at)]),
            outcome,
            reason: None,
        })
    }

    /// The message that started a run, and whether it had to be cut to fit the line.
    fn input(&self, text: &str) -> (InputAccepted, bool) {
        let (text, cut) = clamp_bytes(text, INPUT_TEXT_MAX_BYTES);
        let id = format!("codex-input-{}", self.runs);
        let input = InputAccepted {
            client_request_id: id.clone(),
            input_id: InputId::new(id),
            from: InputSource::User,
            mode: InputMode::Followup,
            text,
            attachments: Vec::new(),
            context_records: Vec::new(),
            created_by: Some(goat2_contracts::Actor::User),
            sender_thread_id: None,
            creation_source: Some(CreationSource::Provider),
            kind: None,
            source: None,
            request_hash: None,
            starts_run: false,
            model_override: None,
            quoted_message: None,
            trigger: None,
        };
        (input, cut)
    }

    fn item(&mut self, run: &RunId, mut body: Body, at: &str) -> Option<TurnItem> {
        self.next_item += 1;
        let id = format!("codex-item-{}", self.next_item);
        match body.get("type").and_then(Value::as_str) {
            Some("user_message") => {
                body.insert("messageId".into(), json!(id));
                body.insert("createdBy".into(), json!("user"));
                body.insert("creationSource".into(), json!("provider"));
                body.insert("inputIntent".into(), json!("steer"));
                body.insert("attachments".into(), json!([]));
            }
            Some("assistant_message") => {
                body.insert("messageId".into(), json!(id));
            }
            _ => {}
        }
        for (key, value) in [
            ("id", json!(id)),
            ("threadId", json!(self.thread.as_str())),
            ("runId", json!(run.as_str())),
            ("providerThreadId", Value::Null),
            ("providerTurnId", Value::Null),
            ("nativeItemRef", Value::Null),
            ("parentItemId", Value::Null),
            ("ordinal", json!(self.next_item)),
            ("status", json!("completed")),
            ("title", Value::Null),
            ("startedAt", Value::Null),
            ("completedAt", json!(at)),
            ("updatedAt", json!(at)),
        ] {
            body.insert(key.into(), value);
        }
        serde_json::from_value::<TurnItem>(Value::Object(body))
            .ok()
            .filter(|item| !matches!(item.body, TurnItemBody::Unknown(_)))
    }
}
