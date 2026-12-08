//! Pi RPC event projection. Ported from v1 `provider-pi/src/server/adapter.ts`
//! (916b5ccc1b2), `extensionDialog.ts`, `piContentText.ts`, and `piToolOutput.ts`.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use goat2_contracts::{
    ContentStreamKind, EngineItemLocator, ItemId, MessageId, NativeItemRef, NativeRefStrength,
    ProviderFailure, ProviderRequestKind, ProviderRetry, RequestId, RequestKind, SubagentOrigin,
    ThreadId, TurnItem, TurnItemBody, TurnItemStatus, UserInputOption, UserInputQuestion,
};
use goat2_engine_api::{EngineEvent, TurnOutcome};
use serde_json::Value;

struct Stream {
    id: String,
    text: String,
    reasoning: bool,
    done: bool,
}

struct Tool {
    name: String,
    args: Value,
    parent: Option<String>,
    active: bool,
}

struct PendingDelta {
    turn_id: String,
    stream_kind: Option<ContentStreamKind>,
    text: String,
}

pub(super) struct Translator {
    thread_id: ThreadId,
    engine_ref: String,
    driver: &'static str,
    provider_instance_id: String,
    secrets: Vec<String>,
    pending_deltas: HashMap<ItemId, PendingDelta>,
    ordinal: u32,
    message: u64,
    streams: BTreeMap<u64, Stream>,
    tools: HashMap<String, Tool>,
    command_output_bytes: HashMap<String, u64>,
    pending: HashSet<String>,
    session_pending: HashSet<String>,
    compaction: Option<String>,
    interrupted: bool,
    failure: Option<String>,
    finished: bool,
    retry: Option<(ProviderRetry, String)>,
    async_tools: HashMap<String, (String, String)>,
    async_latest: Vec<Value>,
    async_emitted: HashMap<(String, String), (String, String, String)>,
    context_window: Option<u64>,
    last_live: Option<u64>,
    message_usage: Option<Value>,
    compact_after: Option<u64>,
}

fn number(v: &Value, key: &str) -> Option<u64> {
    let n = v.get(key)?.as_f64()?.trunc().max(0.0);
    (n <= 9_007_199_254_740_991.0).then_some(n as u64)
}

fn redact_with_needles(input: &str, secrets: &[String]) -> String {
    if secrets.is_empty() || input.is_empty() {
        return input.to_owned();
    }
    let mut out = input.to_owned();
    for secret in secrets {
        if out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), "[redacted]");
        }
    }
    out
}

/// Byte length of the longest suffix of `text` that matches a proper prefix of any secret needle.
fn secret_prefix_holdback(text: &str, secrets: &[String]) -> usize {
    let mut hold = 0usize;
    let text_bytes = text.as_bytes();
    for secret in secrets {
        let secret_bytes = secret.as_bytes();
        let max_len = text_bytes.len().min(secret_bytes.len().saturating_sub(1));
        for len in (hold + 1..=max_len).rev() {
            let start = text_bytes.len() - len;
            if text.is_char_boundary(start) && text_bytes[start..] == secret_bytes[..len] {
                hold = len;
                break;
            }
        }
    }
    hold
}

fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)?.as_str()
}

const PI_FILE_CHANGE_PATCH_MAX_BYTES: usize = 64 * 1024;

fn build_pi_new_file_patch(
    file_path: &str,
    content: &str,
) -> (Option<u32>, Option<u32>, Option<String>, Option<bool>) {
    let clean = file_path.trim_start_matches('/');
    let clean = if clean.is_empty() { "file" } else { clean };
    let trailing_nl = content.ends_with('\n');
    let body = content.strip_suffix('\n').unwrap_or(content);
    let lines: Vec<&str> = if content.is_empty() {
        Vec::new()
    } else {
        body.split('\n').collect()
    };
    let additions = u32::try_from(lines.len()).ok();
    if content.len() > PI_FILE_CHANGE_PATCH_MAX_BYTES * 2 {
        return (additions, Some(0), None, Some(true));
    }
    let mut out = vec![
        format!("diff --git a/{clean} b/{clean}"),
        "new file mode 100644".to_owned(),
        "--- /dev/null".to_owned(),
        format!("+++ b/{clean}"),
    ];
    if !lines.is_empty() {
        out.push(format!("@@ -0,0 +1,{} @@", lines.len()));
        for line in &lines {
            out.push(format!("+{line}"));
        }
        if !trailing_nl {
            out.push("\\ No newline at end of file".to_owned());
        }
    }
    let patch = out.join("\n");
    if patch.len() > PI_FILE_CHANGE_PATCH_MAX_BYTES {
        (additions, Some(0), None, Some(true))
    } else {
        (additions, Some(0), Some(patch), None)
    }
}

fn content(v: &Value) -> String {
    if let Some(text) = v.as_str() {
        return text.to_owned();
    }
    v.as_array()
        .map(|a| {
            a.iter()
                .filter(|x| s(x, "type") == Some("text"))
                .filter_map(|x| s(x, "text"))
                .collect::<String>()
        })
        .unwrap_or_default()
}

// Match v1's structured-output budget before persisting extension-controlled data.
fn bounded(value: &Value) -> bool {
    fn visit(v: &Value, depth: usize, nodes: &mut usize, bytes: &mut usize) -> bool {
        if depth > 32 || *nodes == 0 {
            return false;
        }
        *nodes -= 1;
        let cost = match v {
            Value::Array(a) => {
                let Some(n) = 2usize.checked_add(a.len()) else {
                    return false;
                };
                if n > *bytes {
                    return false;
                }
                *bytes -= n;
                return a.iter().all(|x| visit(x, depth + 1, nodes, bytes));
            }
            Value::Object(o) => {
                if *bytes < 2 {
                    return false;
                }
                *bytes -= 2;
                for (key, val) in o {
                    let n = serde_json::to_string(key).unwrap_or_default().len() + 2;
                    if n > *bytes {
                        return false;
                    }
                    *bytes -= n;
                    if !visit(val, depth + 1, nodes, bytes) {
                        return false;
                    }
                }
                return true;
            }
            _ => serde_json::to_string(v).unwrap_or_default().len(),
        };
        if cost > *bytes {
            return false;
        }
        *bytes -= cost;
        true
    }
    visit(value, 0, &mut 4096, &mut (64 * 1024))
}
fn tool_output(result: &Value, name: &str) -> Option<Value> {
    let mut blocks = match result.get("content") {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(t)) => vec![serde_json::json!({"type":"text","text":t})],
        _ => vec![],
    };
    let mut structured = result.get("structuredContent");
    let details = &result["details"];
    let mcp = name.starts_with("mcp__")
        && s(details, "server").is_some()
        && s(details, "tool").is_some()
        && structured
            .and_then(|x| x.get("content"))
            .is_some_and(Value::is_array);
    if mcp {
        structured = structured.and_then(|x| x.get("structuredContent"));
    }
    let text = content(&Value::Array(blocks.clone()));
    if structured.and_then(Value::as_str) == Some(text.as_str()) {
        structured = None;
    }
    if name == "read"
        && let Some(Value::Object(obj)) = structured
    {
        let image = s(&Value::Object(obj.clone()), "type") == Some("image");
        let note = blocks
            .iter()
            .find(|b| s(b, "type") == Some("text"))
            .and_then(|b| s(b, "text"))
            .unwrap_or("");
        if image
            && obj
                .keys()
                .all(|k| matches!(k.as_str(), "type" | "data" | "mimeType" | "note"))
            && obj.get("note").and_then(Value::as_str) == Some(note)
            && blocks.iter().any(|b| {
                s(b, "type") == Some("image")
                    && b.get("data").and_then(Value::as_str).is_some()
                    && b.get("data") == obj.get("data")
                    && b.get("mimeType").and_then(Value::as_str).is_some()
                    && b.get("mimeType") == obj.get("mimeType")
            })
        {
            structured = None;
        }
    }
    if structured.is_some_and(|v| !bounded(v)) {
        blocks.push(serde_json::json!({"type":"text","text":"Structured output omitted because it exceeds the stored result limit."}));
        return Some(serde_json::json!({"content":blocks}));
    }
    if !mcp && structured.is_none() && blocks.iter().all(|b| s(b, "type") == Some("text")) {
        return (!text.is_empty()).then_some(Value::String(text));
    }
    let mut output = serde_json::json!({"content":blocks});
    if let Some(value) = structured {
        output["structuredContent"] = value.clone();
    }
    Some(output)
}

// UTC RFC3339 without an extra dependency. Based on the civil-from-days conversion.
pub(super) fn now() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let z = seconds / 86400 + 719468;
    let era = z / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + i64::from(m <= 2);
    let day = seconds % 86400;
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        day / 3600,
        day % 3600 / 60,
        day % 60
    )
}
impl Translator {
    pub(super) fn new(
        thread_id: ThreadId,
        engine_ref: String,
        driver: &'static str,
        provider_instance_id: String,
    ) -> Self {
        Self {
            thread_id,
            engine_ref,
            driver,
            provider_instance_id,
            secrets: Vec::new(),
            pending_deltas: HashMap::new(),
            ordinal: 0,
            message: 0,
            streams: BTreeMap::new(),
            tools: HashMap::new(),
            command_output_bytes: HashMap::new(),
            pending: HashSet::new(),
            session_pending: HashSet::new(),
            compaction: None,
            interrupted: false,
            failure: None,
            finished: false,
            retry: None,
            async_tools: HashMap::new(),
            async_latest: Vec::new(),
            async_emitted: HashMap::new(),
            context_window: None,
            last_live: None,
            message_usage: None,
            compact_after: None,
        }
    }
    /// Attach longest-first secret needles to scrub from all emitted Pi events and streaming deltas.
    pub(super) fn with_secrets(mut self, secrets: impl IntoIterator<Item = String>) -> Self {
        let mut needles: Vec<String> = secrets
            .into_iter()
            .filter(|secret| !secret.trim().is_empty())
            .collect();
        needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        needles.dedup();
        self.secrets = needles;
        self
    }
    pub(super) fn start_turn(&mut self) {
        self.ordinal = 0;
        self.message = 0;
        self.streams.clear();
        self.pending_deltas.clear();
        self.tools.clear();
        self.command_output_bytes.clear();
        self.compaction = None;
        self.interrupted = false;
        self.failure = None;
        self.finished = false;
        self.retry = None;
        self.last_live = None;
        self.message_usage = None;
        self.compact_after = None;
    }
    pub(super) fn set_model(&mut self, model: &Value) {
        self.context_window = number(model, "contextWindow").filter(|n| *n > 0);
    }
    fn usage_event(&self, turn: &str, used: u64, max: u64) -> Option<EngineEvent> {
        let mut usage = serde_json::json!({"usedTokens":used,"maxTokens":max});
        if let Some(Value::Object(fields)) = &self.message_usage {
            usage.as_object_mut()?.extend(fields.clone());
        }
        Some(EngineEvent::TokenUsage {
            turn_id: Some(turn.to_owned()),
            usage: serde_json::from_value(usage).ok()?,
        })
    }
    pub(super) fn stats_usage(&self, stats: &Value, turn: &str) -> Option<EngineEvent> {
        let context = &stats["contextUsage"];
        let max = number(context, "contextWindow").filter(|n| *n > 0)?;
        let used = number(context, "tokens").or(self.compact_after)?;
        self.usage_event(turn, used, max)
    }
    /// Ends the turn as failed with a reason GOAT wrote (fixed text, never Pi's).
    pub(super) fn fail(&mut self, reason: &str) {
        self.failure = Some(reason.to_owned());
    }
    pub(super) fn interrupt(&mut self) {
        self.interrupted = true;
    }
    pub(super) fn cancel_interrupt(&mut self) {
        self.interrupted = false;
    }
    /// Call after a request has been resolved or expires. The driver owns RPC replies and timeouts.
    pub(super) fn close_request(&mut self, key: &str) -> Option<EngineEvent> {
        (self.pending.remove(key) || self.session_pending.remove(key)).then(|| {
            EngineEvent::RequestClosed {
                key: key.to_owned(),
            }
        })
    }
    pub(super) fn session_request(&mut self, record: &Value) -> Vec<EngineEvent> {
        let mut events = Vec::new();
        self.request(&mut events, record, "session");
        if let Some(key) = s(record, "id")
            && self.pending.remove(key)
        {
            self.session_pending.insert(key.to_owned());
        }
        self.apply_redaction(events)
    }
    fn item_id(turn: &str, native: &str) -> ItemId {
        ItemId::new(format!("pi:{}:{}:{}", turn.len(), turn, native))
    }
    fn item(
        &mut self,
        turn: &str,
        native: &str,
        status: TurnItemStatus,
        title: Option<String>,
        body: TurnItemBody,
        parent: Option<&str>,
    ) -> TurnItem {
        let at = now();
        let ordinal = self.ordinal;
        self.ordinal = self.ordinal.saturating_add(1);
        TurnItem {
            id: Self::item_id(turn, native),
            thread_id: self.thread_id.clone(),
            run_id: None,
            provider_thread_id: Some(self.engine_ref.clone()),
            provider_turn_id: Some(turn.to_owned()),
            native_item_ref: Some(NativeItemRef {
                driver: self.driver.into(),
                native_id: Some(native.to_owned()),
                strength: NativeRefStrength::Strong,
                fingerprint: None,
                ordinal: None,
            }),
            parent_item_id: parent.map(|p| Self::item_id(turn, p)),
            ordinal,
            status: status.clone(),
            title,
            started_at: Some(at.clone()),
            completed_at: (status != TurnItemStatus::Waiting && status != TurnItemStatus::Running)
                .then(|| at.clone()),
            updated_at: at,
            body,
        }
    }
    fn emit(
        &mut self,
        turn: &str,
        native: &str,
        status: TurnItemStatus,
        title: Option<String>,
        body: TurnItemBody,
        parent: Option<&str>,
    ) -> EngineEvent {
        let item = self.item(turn, native, status, title, body, parent);
        EngineEvent::ItemCompleted {
            turn_id: turn.into(),
            item: Box::new(item),
            locator: Some(EngineItemLocator {
                turn_id: turn.into(),
                item_id: native.into(),
            }),
        }
    }
    fn finish_stream(
        &mut self,
        turn: &str,
        index: u64,
        replacement: Option<&str>,
    ) -> Option<EngineEvent> {
        let stream = self.streams.get_mut(&index)?;
        if stream.done {
            return None;
        }
        stream.done = true;
        if let Some(text) = replacement.filter(|t| !t.is_empty()) {
            stream.text = text.into();
        }
        if stream.text.is_empty() {
            return None;
        }
        let (id, text, reasoning) = (stream.id.clone(), stream.text.clone(), stream.reasoning);
        let body = if reasoning {
            TurnItemBody::Reasoning {
                text,
                streaming: false,
            }
        } else {
            TurnItemBody::AssistantMessage {
                phase: None,
                delivery: None,
                message_id: MessageId::new(Self::item_id(turn, &id).0),
                text,
                attachments: None,
                streaming: false,
            }
        };
        Some(self.emit(turn, &id, TurnItemStatus::Completed, None, body, None))
    }
    fn finish_streams(&mut self, turn: &str) -> Vec<EngineEvent> {
        let indices: Vec<_> = self.streams.keys().copied().collect();
        indices
            .into_iter()
            .filter_map(|i| self.finish_stream(turn, i, None))
            .collect()
    }
    pub(super) fn translate(&mut self, record: &Value, turn_id: &str) -> Vec<EngineEvent> {
        let out = self.translate_raw(record, turn_id);
        self.apply_redaction(out)
    }
    fn translate_raw(&mut self, record: &Value, turn_id: &str) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        match s(record, "type").unwrap_or("") {
            "message_start" if s(&record["message"], "role") == Some("assistant") => {
                self.message += 1;
                self.streams.clear();
            }
            "message_update" => {
                let usage = &record["usage"];
                if let Some(used) = number(usage, "totalTokens").filter(|n| *n > 0) {
                    let mut fields = serde_json::Map::new();
                    let cached = number(usage, "cacheRead");
                    if let Some(input) = number(usage, "input")
                        .and_then(|n| n.checked_add(cached.unwrap_or(0)))
                        .and_then(|n| n.checked_add(number(usage, "cacheWrite").unwrap_or(0)))
                    {
                        fields.insert("inputTokens".into(), input.into());
                    }
                    if let Some(n) = cached {
                        fields.insert("cachedInputTokens".into(), n.into());
                    }
                    if let Some(n) = number(usage, "output") {
                        fields.insert("outputTokens".into(), n.into());
                    }
                    self.message_usage = Some(Value::Object(fields));
                    if self.last_live != Some(used)
                        && let Some(max) = self.context_window
                    {
                        self.last_live = Some(used);
                        if let Some(event) = self.usage_event(turn_id, used, max) {
                            out.push(event);
                        }
                    }
                }
                if let Some((retry, message)) = self.retry.take() {
                    out.push(self.retry_item(
                        turn_id,
                        retry,
                        message,
                        TurnItemStatus::Completed,
                        true,
                    ));
                    self.failure = None;
                }
                let d = &record["assistantMessageEvent"];
                let kind = s(d, "type").unwrap_or("");
                let index = d.get("contentIndex").and_then(Value::as_u64).unwrap_or(0);
                if kind.ends_with("_start") {
                    if let Some(item) = self.streams.get_mut(&index).filter(|item| !item.done) {
                        item.text.clear();
                    }
                    return out;
                }
                if matches!(
                    kind,
                    "text_delta" | "thinking_delta" | "text_end" | "thinking_end"
                ) {
                    let item = self.streams.entry(index).or_insert_with(|| Stream {
                        id: format!("{turn_id}:m{}:c{index}", self.message),
                        text: String::new(),
                        reasoning: kind.starts_with("thinking"),
                        done: false,
                    });
                    if kind.ends_with("_delta") && !item.done {
                        let delta = s(d, "delta").unwrap_or("");
                        item.text.push_str(delta);
                        if !delta.is_empty() {
                            let item_id = Self::item_id(turn_id, &item.id);
                            out.push(if item.reasoning {
                                EngineEvent::ContentDelta {
                                    turn_id: turn_id.into(),
                                    item_id,
                                    stream_kind: ContentStreamKind::ReasoningText,
                                    text: delta.into(),
                                }
                            } else {
                                EngineEvent::TextDelta {
                                    turn_id: turn_id.into(),
                                    item_id,
                                    text: delta.into(),
                                }
                            });
                        }
                    }
                    if kind.ends_with("_end")
                        && let Some(e) = self.finish_stream(
                            turn_id,
                            index,
                            s(d, "content").or_else(|| s(d, "thinking")),
                        )
                    {
                        out.push(e);
                    }
                }
            }
            "message_end" if s(&record["message"], "role") == Some("assistant") => {
                out.extend(self.finish_streams(turn_id));
                let m = &record["message"];
                if s(m, "stopReason") == Some("error") {
                    self.failure = Some(super::failure::safe(
                        s(m, "errorMessage"),
                        "Pi reported a model error.",
                    ));
                }
                if s(m, "stopReason") == Some("aborted") {
                    self.interrupted = true;
                }
            }
            "tool_execution_start" | "tool_execution_update" | "tool_execution_end" => {
                let Some(id) = s(record, "toolCallId") else {
                    return out;
                };
                let phase = s(record, "type").unwrap_or("");
                if phase == "tool_execution_start" {
                    self.tools.insert(
                        id.into(),
                        Tool {
                            name: s(record, "toolName").unwrap_or("tool").into(),
                            args: record.get("args").cloned().unwrap_or(Value::Null),
                            parent: s(record, "parentToolCallId").map(str::to_owned),
                            active: true,
                        },
                    );
                }
                let tool = self.tools.get(id);
                let name = s(record, "toolName")
                    .or_else(|| tool.map(|t| t.name.as_str()))
                    .unwrap_or("tool")
                    .to_owned();
                let args = record
                    .get("args")
                    .filter(|v| !v.is_null())
                    .cloned()
                    .or_else(|| tool.map(|t| t.args.clone()))
                    .unwrap_or(Value::Null);
                let parent = s(record, "parentToolCallId")
                    .map(str::to_owned)
                    .or_else(|| tool.and_then(|t| t.parent.clone()));
                let result = if phase == "tool_execution_end" {
                    &record["result"]
                } else {
                    &record["partialResult"]
                };
                if phase == "tool_execution_update"
                    && matches!(name.as_str(), "bash" | "powershell")
                {
                    let tail = content(&result["content"]);
                    let total = number(&result["details"]["truncation"], "totalBytes")
                        .unwrap_or(tail.len() as u64);
                    let previous = self
                        .command_output_bytes
                        .insert(id.to_owned(), total)
                        .unwrap_or(0);
                    if total > previous {
                        let mut start = tail
                            .len()
                            .saturating_sub((total - previous).min(usize::MAX as u64) as usize);
                        while !tail.is_char_boundary(start) {
                            start += 1;
                        }
                        if start < tail.len() {
                            out.push(EngineEvent::ContentDelta {
                                turn_id: turn_id.into(),
                                item_id: Self::item_id(turn_id, id),
                                stream_kind: ContentStreamKind::CommandOutput,
                                text: tail[start..].into(),
                            });
                        }
                    }
                }
                let subagent_tool = name == "subagent"
                    || (self.driver == "omo"
                        && matches!(
                            name.as_str(),
                            "task" | "team_create" | "workpool" | "workflow"
                        ));
                if subagent_tool {
                    self.subagents(&mut out, turn_id, id, result, phase == "tool_execution_end");
                }
                if phase != "tool_execution_end" {
                    return out;
                }
                if let Some(tool) = self.tools.get_mut(id) {
                    tool.active = false;
                }
                let error = record
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let status = if error {
                    if self.interrupted {
                        TurnItemStatus::Interrupted
                    } else {
                        TurnItemStatus::Failed
                    }
                } else {
                    TurnItemStatus::Completed
                };
                let text = content(&result["content"]);
                let body = if name == "bash" || name == "powershell" {
                    TurnItemBody::CommandExecution {
                        input: s(&args, "command").unwrap_or("").into(),
                        command_actions: None,
                        output: (!text.is_empty()).then_some(text),
                        output_omitted: None,
                        output_indicates_failure: None,
                        exit_code: result
                            .pointer("/structuredContent/exit_code")
                            .or_else(|| result.pointer("/details/exitCode"))
                            .and_then(Value::as_i64)
                            .and_then(|n| i32::try_from(n).ok()),
                    }
                } else if (name == "edit" || name == "write")
                    && (s(&args, "path").or_else(|| s(&args, "file_path"))).is_some()
                {
                    let file_name = s(&args, "path")
                        .or_else(|| s(&args, "file_path"))
                        .unwrap_or("")
                        .to_owned();
                    let diff_str = s(&result["details"], "patch")
                        .or_else(|| s(&result["details"], "diff"))
                        .map(str::to_owned)
                        .or_else(|| (error && !text.trim().is_empty()).then_some(text));
                    let (additions, deletions, patch, patch_omitted) = if name == "write"
                        && !error
                        && diff_str.is_none()
                        && let Some(content) = s(&args, "content")
                    {
                        build_pi_new_file_patch(&file_name, content)
                    } else {
                        (None, None, None, None)
                    };
                    TurnItemBody::FileChange {
                        file_name,
                        additions,
                        deletions,
                        diff_str,
                        patch,
                        patch_omitted,
                        changes: None,
                    }
                } else {
                    // A failed subagent tool's result is the child's error text, which can quote a
                    // key: show a fixed sentence instead (v1 shows the raw result here).
                    let output = if error && subagent_tool {
                        let detail = format!(
                            "{text}\n{}",
                            result
                                .get("structuredContent")
                                .map(Value::to_string)
                                .unwrap_or_default()
                        );
                        Some(Value::String(super::failure::safe(
                            Some(&detail),
                            "Pi subagent failed.",
                        )))
                    } else {
                        tool_output(result, &name)
                    };
                    TurnItemBody::DynamicTool {
                        tool_name: Some(name.clone()),
                        input: if args.is_null() {
                            serde_json::json!({})
                        } else {
                            args
                        },
                        output,
                        output_omitted: None,
                        tool_summary: None,
                        output_meta: None,
                    }
                };
                out.push(self.emit(turn_id, id, status, Some(name), body, parent.as_deref()));
            }
            "compaction_start" => {
                self.compaction = Some(format!("{turn_id}:compaction:{}", self.ordinal));
            }
            "compaction_end" => {
                if !record["result"].is_null() {
                    self.compact_after = number(&record["result"], "estimatedTokensAfter");
                }
                let id = self
                    .compaction
                    .take()
                    .unwrap_or_else(|| format!("{turn_id}:compaction:{}", self.ordinal));
                let result = &record["result"];
                let status = if result.is_null() {
                    if record["aborted"] == true {
                        TurnItemStatus::Cancelled
                    } else {
                        TurnItemStatus::Failed
                    }
                } else {
                    TurnItemStatus::Completed
                };
                let summary = s(result, "summary").map(str::to_owned).or_else(|| {
                    (status == TurnItemStatus::Failed).then(|| {
                        super::failure::safe(
                            s(record, "errorMessage"),
                            "Pi context compaction failed.",
                        )
                    })
                });
                if !result.is_null() && record["willRetry"] == true {
                    self.failure = None;
                }
                out.push(self.emit(
                    turn_id,
                    &id,
                    status,
                    Some("Compaction".into()),
                    TurnItemBody::Compaction {
                        driver: Some(self.driver.into()),
                        summary,
                        before_token_count: result.get("tokensBefore").and_then(Value::as_u64),
                        after_token_count:
                            result.get("estimatedTokensAfter").and_then(Value::as_u64),
                    },
                    None,
                ));
            }
            "extension_ui_request"
                if s(record, "method") == Some("setWidget")
                    && s(record, "widgetKey") == Some("subagent-async") =>
            {
                if let Some(lines) = record.get("widgetLines").and_then(Value::as_array) {
                    for line in lines.iter().filter_map(Value::as_str) {
                        if line.len() > 262144 {
                            continue;
                        }
                        if let Some(json) = line.strip_prefix("PI_SUBAGENT_ASYNC_JSON:")
                            && let Ok(snapshot) = serde_json::from_str::<Value>(json)
                            && let Some(runs) = snapshot.get("runs").and_then(Value::as_array)
                        {
                            self.async_latest = runs.iter().take(128).cloned().collect();
                            self.async_snapshot(&mut out, turn_id);
                        }
                    }
                }
            }
            "extension_ui_request" => self.request(&mut out, record, turn_id),
            "extension_error" => {
                // The extension path, event name and error text all come from Pi and can carry a
                // credential: the item says only that an extension failed.
                let name = "Pi extension";
                let message = "Pi extension failed.".to_owned();
                let id = format!("extension-error:{turn_id}:{}", self.ordinal);
                let mut e = self.error(turn_id, &id, message);
                if let EngineEvent::ItemCompleted { item, .. } = &mut e {
                    item.title = Some(name.to_owned());
                    if let TurnItemBody::Error { failure, .. } = &mut item.body {
                        failure.retryable = Some(false);
                    }
                }
                out.push(e);
            }
            "auto_retry_start" => {
                let attempt = record
                    .get("attempt")
                    .and_then(Value::as_u64)
                    .unwrap_or(1)
                    .clamp(1, u32::MAX as u64) as u32;
                let max = record
                    .get("maxAttempts")
                    .and_then(Value::as_u64)
                    .unwrap_or(attempt as u64)
                    .clamp(attempt as u64, u32::MAX as u64) as u32;
                let safe_message =
                    super::failure::safe(s(record, "errorMessage"), "Pi provider request failed.");
                if super::failure::class_of(&safe_message).0
                    == goat2_contracts::ProviderFailureClass::UsageLimit
                {
                    out.push(EngineEvent::UsageLimited {
                        turn_id: Some(turn_id.into()),
                        message: safe_message.clone(),
                        reset_at: None,
                    });
                }
                self.retry = Some((
                    ProviderRetry {
                        attempt,
                        max_attempts: Some(max),
                        retry_delay_ms: Some(
                            record.get("delayMs").and_then(Value::as_u64).unwrap_or(0),
                        ),
                    },
                    safe_message,
                ));
            }
            "auto_retry_end" => {
                if record["success"] == true {
                    if let Some((mut retry, message)) = self.retry.take() {
                        if let Some(n) = record.get("attempt").and_then(Value::as_u64) {
                            retry.attempt = n.clamp(1, u32::MAX as u64) as u32;
                        }
                        out.push(self.retry_item(
                            turn_id,
                            retry,
                            message,
                            TurnItemStatus::Completed,
                            true,
                        ));
                    }
                    self.failure = None;
                } else {
                    let message =
                        super::failure::safe(s(record, "finalError"), "Pi auto-retry failed.");
                    let attempt = record
                        .get("attempt")
                        .and_then(Value::as_u64)
                        .unwrap_or(1)
                        .clamp(1, u32::MAX as u64) as u32;
                    let mut retry = self.retry.take().map(|x| x.0).unwrap_or(ProviderRetry {
                        attempt,
                        max_attempts: Some(attempt),
                        retry_delay_ms: None,
                    });
                    retry.attempt = attempt;
                    self.retry = Some((retry, message.clone()));
                    self.failure = Some(message);
                }
            }
            "agent_error" => {
                self.failure = Some(super::failure::safe(
                    s(record, "error")
                        .or_else(|| s(record, "message"))
                        .or_else(|| s(record, "errorMessage")),
                    "Pi agent error.",
                ));
            }
            "agent_settled" if !self.finished => {
                out.extend(self.finish_streams(turn_id));
                for key in std::mem::take(&mut self.pending) {
                    out.push(EngineEvent::RequestClosed { key });
                }
                if let Some((retry, message)) = self.retry.take() {
                    let status = if self.interrupted || record["aborted"] == true {
                        TurnItemStatus::Interrupted
                    } else if self.failure.is_some() {
                        TurnItemStatus::Failed
                    } else {
                        TurnItemStatus::Completed
                    };
                    out.push(self.retry_item(
                        turn_id,
                        retry,
                        message,
                        status.clone(),
                        status != TurnItemStatus::Failed,
                    ));
                }
                let outcome = if self.interrupted || record["aborted"] == true {
                    TurnOutcome::Interrupted
                } else if let Some(reason) = self.failure.take() {
                    let (failure_class, auth_required) = super::failure::class_of(&reason);
                    if auth_required {
                        out.push(EngineEvent::AuthRequired {
                            key: None,
                            turn_id: Some(turn_id.into()),
                            url: None,
                            message: reason.clone(),
                        });
                    }
                    if failure_class == goat2_contracts::ProviderFailureClass::UsageLimit {
                        out.push(EngineEvent::UsageLimited {
                            turn_id: Some(turn_id.into()),
                            message: reason.clone(),
                            reset_at: None,
                        });
                    }
                    let id = format!("error:{turn_id}:{}", self.ordinal);
                    if !out.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::Error { retry: Some(_), .. }))) {
                        out.push(self.error(turn_id, &id, reason.clone()));
                    }
                    TurnOutcome::Failed { reason }
                } else {
                    TurnOutcome::Done
                };
                self.finished = true;
                out.push(EngineEvent::TurnFinished {
                    turn_id: turn_id.into(),
                    outcome,
                });
            }
            _ => {}
        }
        out
    }
    fn redact_str(&self, input: &str) -> String {
        redact_with_needles(input, &self.secrets)
    }
    fn redact_string_in_place(&self, value: &mut String) {
        if self.secrets.is_empty() || value.is_empty() {
            return;
        }
        let redacted = self.redact_str(value);
        if redacted != *value {
            *value = redacted;
        }
    }
    fn redact_opt_string(&self, value: &mut Option<String>) {
        if let Some(text) = value.as_mut() {
            self.redact_string_in_place(text);
        }
    }
    fn redact_value(&self, value: &mut Value) {
        if self.secrets.is_empty() {
            return;
        }
        match value {
            Value::String(text) => self.redact_string_in_place(text),
            Value::Array(items) => {
                for item in items {
                    self.redact_value(item);
                }
            }
            Value::Object(map) => {
                for entry in map.values_mut() {
                    self.redact_value(entry);
                }
            }
            _ => {}
        }
    }
    fn redact_turn_item(&self, item: &mut TurnItem) {
        if self.secrets.is_empty() {
            return;
        }
        self.redact_opt_string(&mut item.title);
        match &mut item.body {
            TurnItemBody::UserMessage { text, .. }
            | TurnItemBody::AssistantMessage { text, .. }
            | TurnItemBody::Reasoning { text, .. } => self.redact_string_in_place(text),
            TurnItemBody::ProposedPlan { markdown, .. } => self.redact_string_in_place(markdown),
            TurnItemBody::TodoList {
                steps, explanation, ..
            } => {
                for step in steps {
                    self.redact_string_in_place(&mut step.text);
                }
                self.redact_opt_string(explanation);
            }
            TurnItemBody::UserInputRequest { questions, .. } => {
                for question in questions {
                    self.redact_string_in_place(&mut question.header);
                    self.redact_string_in_place(&mut question.question);
                    for option in &mut question.options {
                        self.redact_string_in_place(&mut option.label);
                        self.redact_string_in_place(&mut option.description);
                    }
                }
            }
            TurnItemBody::ApprovalRequest { prompt, reason, .. } => {
                self.redact_opt_string(prompt);
                self.redact_opt_string(reason);
            }
            TurnItemBody::FileChange {
                diff_str, patch, ..
            } => {
                self.redact_opt_string(diff_str);
                self.redact_opt_string(patch);
            }
            TurnItemBody::CommandExecution { input, output, .. } => {
                self.redact_string_in_place(input);
                self.redact_opt_string(output);
            }
            TurnItemBody::WebSearch { patterns, .. } => {
                if let Some(patterns) = patterns.as_mut() {
                    for pattern in patterns {
                        self.redact_string_in_place(pattern);
                    }
                }
            }
            TurnItemBody::FileSearch { pattern, .. } => self.redact_opt_string(pattern),
            TurnItemBody::DynamicTool {
                input,
                output,
                tool_summary,
                ..
            } => {
                self.redact_value(input);
                if let Some(output) = output.as_mut() {
                    self.redact_value(output);
                }
                self.redact_opt_string(tool_summary);
            }
            TurnItemBody::Compaction { summary, .. } => self.redact_opt_string(summary),
            TurnItemBody::Subagent {
                prompt,
                progress,
                result,
                ..
            } => {
                self.redact_string_in_place(prompt);
                self.redact_opt_string(progress);
                self.redact_opt_string(result);
            }
            TurnItemBody::Error { failure, .. } => {
                self.redact_string_in_place(&mut failure.message);
                self.redact_opt_string(&mut failure.log);
            }
            _ => {}
        }
    }
    fn flush_pending_delta(&mut self, item_id: &ItemId, out: &mut Vec<EngineEvent>) {
        if let Some(pending) = self.pending_deltas.remove(item_id) {
            let text = self.redact_str(&pending.text);
            if !text.is_empty() {
                out.push(match pending.stream_kind {
                    None => EngineEvent::TextDelta {
                        turn_id: pending.turn_id,
                        item_id: item_id.clone(),
                        text,
                    },
                    Some(stream_kind) => EngineEvent::ContentDelta {
                        turn_id: pending.turn_id,
                        item_id: item_id.clone(),
                        stream_kind,
                        text,
                    },
                });
            }
        }
    }
    fn flush_all_pending_deltas(&mut self, out: &mut Vec<EngineEvent>) {
        let keys: Vec<ItemId> = self.pending_deltas.keys().cloned().collect();
        for key in keys {
            self.flush_pending_delta(&key, out);
        }
    }
    fn push_delta_event(
        &mut self,
        turn_id: String,
        item_id: ItemId,
        stream_kind: Option<ContentStreamKind>,
        text: String,
        out: &mut Vec<EngineEvent>,
    ) {
        let entry = self
            .pending_deltas
            .entry(item_id.clone())
            .or_insert_with(|| PendingDelta {
                turn_id: turn_id.clone(),
                stream_kind,
                text: String::new(),
            });
        if entry.stream_kind != stream_kind {
            // Stream kind changed unexpectedly on the same item id; flush previous first.
            let prev = std::mem::replace(
                entry,
                PendingDelta {
                    turn_id: turn_id.clone(),
                    stream_kind,
                    text: String::new(),
                },
            );
            let flushed = redact_with_needles(&prev.text, &self.secrets);
            if !flushed.is_empty() {
                out.push(match prev.stream_kind {
                    None => EngineEvent::TextDelta {
                        turn_id: prev.turn_id,
                        item_id: item_id.clone(),
                        text: flushed,
                    },
                    Some(kind) => EngineEvent::ContentDelta {
                        turn_id: prev.turn_id,
                        item_id: item_id.clone(),
                        stream_kind: kind,
                        text: flushed,
                    },
                });
            }
        }
        let mut combined = String::with_capacity(entry.text.len() + text.len());
        combined.push_str(&entry.text);
        combined.push_str(&text);
        let cleaned = redact_with_needles(&combined, &self.secrets);
        let hold = secret_prefix_holdback(&cleaned, &self.secrets);
        let emit_len = cleaned.len() - hold;
        let emit_text = cleaned[..emit_len].to_owned();
        if let Some(entry) = self.pending_deltas.get_mut(&item_id) {
            entry.turn_id = turn_id.clone();
            entry.text = cleaned[emit_len..].to_owned();
            if entry.text.is_empty() {
                self.pending_deltas.remove(&item_id);
            }
        }
        if !emit_text.is_empty() {
            out.push(match stream_kind {
                None => EngineEvent::TextDelta {
                    turn_id,
                    item_id,
                    text: emit_text,
                },
                Some(kind) => EngineEvent::ContentDelta {
                    turn_id,
                    item_id,
                    stream_kind: kind,
                    text: emit_text,
                },
            });
        }
    }
    fn apply_redaction(&mut self, events: Vec<EngineEvent>) -> Vec<EngineEvent> {
        if self.secrets.is_empty() {
            return events;
        }
        let mut out = Vec::with_capacity(events.len());
        for event in events {
            match event {
                EngineEvent::TextDelta {
                    turn_id,
                    item_id,
                    text,
                } => self.push_delta_event(turn_id, item_id, None, text, &mut out),
                EngineEvent::ContentDelta {
                    turn_id,
                    item_id,
                    stream_kind,
                    text,
                } => self.push_delta_event(turn_id, item_id, Some(stream_kind), text, &mut out),
                EngineEvent::ItemCompleted {
                    turn_id,
                    mut item,
                    locator,
                } => {
                    self.flush_pending_delta(&item.id, &mut out);
                    self.redact_turn_item(&mut item);
                    out.push(EngineEvent::ItemCompleted {
                        turn_id,
                        item,
                        locator,
                    });
                }
                EngineEvent::RequestOpened {
                    turn_id,
                    key,
                    item_id,
                    kind,
                    mut summary,
                    mut item,
                } => {
                    self.redact_string_in_place(&mut summary);
                    if let Some(item) = item.as_deref_mut() {
                        self.redact_turn_item(item);
                    }
                    out.push(EngineEvent::RequestOpened {
                        turn_id,
                        key,
                        item_id,
                        kind,
                        summary,
                        item,
                    });
                }
                EngineEvent::SessionRequestOpened {
                    key,
                    item_id,
                    kind,
                    mut summary,
                    mut item,
                } => {
                    self.redact_string_in_place(&mut summary);
                    if let Some(item) = item.as_deref_mut() {
                        self.redact_turn_item(item);
                    }
                    out.push(EngineEvent::SessionRequestOpened {
                        key,
                        item_id,
                        kind,
                        summary,
                        item,
                    });
                }
                EngineEvent::SubagentUpdate {
                    turn_id,
                    subagent_id,
                    status,
                    mut title,
                    mut progress,
                } => {
                    self.redact_opt_string(&mut title);
                    self.redact_opt_string(&mut progress);
                    out.push(EngineEvent::SubagentUpdate {
                        turn_id,
                        subagent_id,
                        status,
                        title,
                        progress,
                    });
                }
                EngineEvent::AuthRequired {
                    key,
                    turn_id,
                    url,
                    mut message,
                } => {
                    self.redact_string_in_place(&mut message);
                    out.push(EngineEvent::AuthRequired {
                        key,
                        turn_id,
                        url,
                        message,
                    });
                }
                EngineEvent::TurnFinished {
                    turn_id,
                    mut outcome,
                } => {
                    self.flush_all_pending_deltas(&mut out);
                    if let TurnOutcome::Failed { reason } = &mut outcome {
                        self.redact_string_in_place(reason);
                    }
                    out.push(EngineEvent::TurnFinished { turn_id, outcome });
                }
                EngineEvent::Exited { mut reason } => {
                    self.flush_all_pending_deltas(&mut out);
                    self.redact_string_in_place(&mut reason);
                    out.push(EngineEvent::Exited { reason });
                }
                other => out.push(other),
            }
        }
        out
    }
    fn retry_item(
        &mut self,
        turn: &str,
        retry: ProviderRetry,
        message: String,
        status: TurnItemStatus,
        retryable: bool,
    ) -> EngineEvent {
        let id = format!("terminal-failure:{turn}");
        self.emit(
            turn,
            &id,
            status,
            None,
            TurnItemBody::Error {
                failure: ProviderFailure {
                    class: super::failure::class_of(&message).0,
                    message,
                    code: None,
                    retryable: Some(retryable),
                    reset_at: None,
                    log: None,
                },
                retry: Some(retry),
            },
            None,
        )
    }
    fn error(&mut self, turn: &str, id: &str, message: String) -> EngineEvent {
        self.emit(
            turn,
            id,
            TurnItemStatus::Failed,
            None,
            TurnItemBody::Error {
                failure: ProviderFailure {
                    class: super::failure::class_of(&message).0,
                    message,
                    code: None,
                    retryable: None,
                    reset_at: None,
                    log: None,
                },
                retry: None,
            },
            None,
        )
    }
    fn request(&mut self, out: &mut Vec<EngineEvent>, event: &Value, turn: &str) {
        let Some(method) = s(event, "method") else {
            return;
        };
        if !matches!(method, "confirm" | "select" | "input" | "editor") {
            return;
        }
        let Some(id) = s(event, "id") else {
            return;
        };
        if !self.pending.insert(id.into()) {
            return;
        }
        let title = s(event, "title")
            .filter(|t| !t.trim().is_empty())
            .unwrap_or("Question");
        let detail = s(event, "message")
            .or_else(|| s(event, "placeholder"))
            .filter(|t| !t.trim().is_empty());
        let request_id = RequestId::new(Self::item_id(turn, id).0);
        let is_screen_confirm = method == "confirm" && title == "Allow Screen tool?";
        let summary = if is_screen_confirm {
            "Screen tool".to_owned()
        } else {
            detail.unwrap_or(title).to_owned()
        };
        let body = if method == "confirm" {
            if is_screen_confirm {
                TurnItemBody::ApprovalRequest {
                    request_id,
                    request_kind: ProviderRequestKind::Command,
                    prompt: Some("Screen tool".to_owned()),
                    reason: detail.map(str::to_owned),
                    options: None,
                }
            } else {
                let file = matches!(title, "Allow edit?" | "Allow write?");
                TurnItemBody::ApprovalRequest {
                    request_id,
                    request_kind: if file {
                        ProviderRequestKind::FileChange
                    } else {
                        ProviderRequestKind::Command
                    },
                    prompt: Some(summary.clone()),
                    reason: None,
                    options: None,
                }
            }
        } else {
            let options = if method == "select" {
                event
                    .get("options")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(|v| UserInputOption {
                                label: if v.is_empty() { "Empty value" } else { v }.into(),
                                description: if v.is_empty() { "Empty value" } else { v }.into(),
                                value: Some(v.into()),
                                preview: None,
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            } else if method == "input" {
                vec![UserInputOption {
                    label: "Submit empty value".into(),
                    description: "Send an empty string to the extension.".into(),
                    value: Some("".into()),
                    preview: None,
                }]
            } else {
                vec![]
            };
            let question = self
                .structured_question(event)
                .map(|(question, _)| question);
            TurnItemBody::UserInputRequest {
                restart_message_eligible: question
                    .as_ref()
                    .map(|q| !q.question.trim().is_empty())
                    .unwrap_or(!summary.trim().is_empty())
                    .then_some(true),
                request_id,
                questions: vec![question.unwrap_or(UserInputQuestion {
                    id: id.into(),
                    header: if detail.is_some() { title } else { "Question" }.into(),
                    question: summary.clone(),
                    options,
                    multi_select: None,
                    allow_custom_answer: None,
                    initial_answer:
                        (method == "editor").then(|| s(event, "prefill").unwrap_or("").into()),
                    required: None,
                })],
            }
        };
        let item = self.item(
            turn,
            id,
            TurnItemStatus::Waiting,
            Some(title.into()),
            body,
            None,
        );
        out.push(EngineEvent::RequestOpened {
            turn_id: turn.into(),
            key: id.into(),
            item_id: Some(item.id.clone()),
            kind: if method == "confirm" {
                RequestKind::Approval
            } else {
                RequestKind::Question
            },
            summary,
            item: Some(Box::new(item)),
        });
    }
    pub(super) fn structured_question(
        &self,
        event: &Value,
    ) -> Option<(UserInputQuestion, super::dialog::Route)> {
        let id = s(event, "id")?;
        self.tools
            .values()
            .filter(|tool| tool.active && tool.name == "ask_user_question")
            .find_map(|tool| super::dialog::recognize(id, event, &tool.args))
    }
    fn async_snapshot(&mut self, out: &mut Vec<EngineEvent>, _turn: &str) {
        for run in self.async_latest.clone() {
            let Some(run_id) = s(&run, "id") else {
                continue;
            };
            let Some((tool, turn)) = self.async_tools.get(run_id).cloned() else {
                continue;
            };
            let mut unsettled = false;
            if let Some(children) = run.get("children").and_then(Value::as_array) {
                for child in children.iter().take(256) {
                    let (Some(id), Some(agent), Some(state)) =
                        (s(child, "id"), s(child, "agent"), s(child, "state"))
                    else {
                        continue;
                    };
                    if s(child, "kind") != Some("step") {
                        continue;
                    }
                    let status = match state {
                        "queued" => "pending",
                        "running" => "running",
                        "paused" => "waiting",
                        "complete" | "partial" => "completed",
                        "failed" | "rejected" => "failed",
                        "stopped" => "interrupted",
                        _ => continue,
                    };
                    unsettled |= matches!(status, "pending" | "running" | "waiting");
                    let key = (run_id.to_owned(), id.to_owned());
                    let model = s(child, "model").unwrap_or("");
                    if self
                        .async_emitted
                        .get(&key)
                        .is_some_and(|(_, old_status, old_model)| {
                            old_status == status && old_model == model
                        })
                    {
                        continue;
                    }
                    self.async_emitted
                        .insert(key, (agent.to_owned(), status.to_owned(), model.to_owned()));
                    let result = serde_json::json!({"details":{"results":[{"agent":agent,"task":"","asyncMemberId":id,"asyncStatus":status}]}});
                    self.subagents(out, &turn, &tool, &result, false);
                }
            }
            if !unsettled
                && matches!(
                    s(&run, "state"),
                    Some("complete" | "partial" | "failed" | "rejected" | "stopped")
                )
            {
                let final_status = if matches!(s(&run, "state"), Some("complete" | "partial")) {
                    "completed"
                } else {
                    "interrupted"
                };
                let missing: Vec<_> = self
                    .async_emitted
                    .iter()
                    .filter(|((id, _), (_, status, _))| {
                        id == run_id && matches!(status.as_str(), "pending" | "running" | "waiting")
                    })
                    .map(|((_, id), (agent, _, _))| (id.clone(), agent.clone()))
                    .collect();
                for (id, agent) in missing {
                    let result = serde_json::json!({"details":{"results":[{"agent":agent,"task":"","asyncMemberId":id,"asyncStatus":final_status}]}});
                    self.subagents(out, &turn, &tool, &result, false);
                }
                self.async_emitted.retain(|(id, _), _| id != run_id);
                self.async_tools.remove(run_id);
            }
        }
    }
    fn subagents(
        &mut self,
        out: &mut Vec<EngineEvent>,
        turn: &str,
        tool: &str,
        result: &Value,
        ended: bool,
    ) {
        let Some(results) = result.pointer("/details/results").and_then(Value::as_array) else {
            return;
        };
        if results.is_empty()
            && let Some(id) = result.pointer("/details/asyncId").and_then(Value::as_str)
            && self.async_tools.len() < 128
        {
            self.async_tools
                .entry(id.to_owned())
                .or_insert_with(|| (tool.to_owned(), turn.to_owned()));
            self.async_snapshot(out, turn);
        }
        for (index, entry) in results.iter().enumerate() {
            let (Some(agent), Some(task)) = (s(entry, "agent"), s(entry, "task")) else {
                continue;
            };
            let suffix = s(entry, "asyncMemberId")
                .map(str::to_owned)
                .or_else(|| {
                    entry
                        .get("step")
                        .and_then(Value::as_i64)
                        .map(|n| n.to_string())
                })
                .unwrap_or_else(|| index.to_string());
            let id = format!("{tool}:subagent:{suffix}");
            let finished = match s(entry, "asyncStatus") {
                Some("pending" | "waiting" | "running") => false,
                Some("completed" | "failed" | "interrupted") => true,
                _ => ended || entry["finished"] == true,
            };
            let status = match s(entry, "asyncStatus") {
                Some("pending") => TurnItemStatus::Pending,
                Some("waiting") => TurnItemStatus::Waiting,
                Some("running") => TurnItemStatus::Running,
                Some("completed") => TurnItemStatus::Completed,
                Some("failed") => TurnItemStatus::Failed,
                Some("interrupted") => TurnItemStatus::Interrupted,
                _ if finished && s(entry, "stopReason") == Some("aborted") => {
                    TurnItemStatus::Interrupted
                }
                _ if finished
                    && (s(entry, "stopReason") == Some("error")
                        || entry.get("exitCode").and_then(Value::as_i64).unwrap_or(0) != 0) =>
                {
                    TurnItemStatus::Failed
                }
                _ if finished => TurnItemStatus::Completed,
                _ => TurnItemStatus::Running,
            };
            let failed = matches!(status, TurnItemStatus::Failed | TurnItemStatus::Interrupted);
            // A failed child's error text or stderr is never passed on; its last answer may be.
            let text = if failed
                && let Some(detail) = s(entry, "errorMessage").or_else(|| s(entry, "stderr"))
            {
                super::failure::safe(Some(detail), "Pi subagent failed.")
            } else {
                String::new()
            };
            let text = if text.is_empty() {
                entry
                    .get("messages")
                    .and_then(Value::as_array)
                    .and_then(|a| {
                        a.iter()
                            .rev()
                            .filter(|m| s(m, "role") == Some("assistant"))
                            .map(|m| content(&m["content"]))
                            .find(|t| !t.is_empty())
                    })
                    .unwrap_or_default()
            } else {
                text
            };
            out.push(EngineEvent::SubagentUpdate {
                turn_id: Some(turn.into()),
                subagent_id: id.clone(),
                status: status.clone(),
                title: Some(agent.into()),
                progress: (!finished && !text.is_empty()).then(|| text.chars().take(200).collect()),
            });
            if finished {
                let model = s(entry, "model").and_then(|m| {
                    let trimmed = m.trim();
                    (!trimmed.is_empty()
                        && trimmed.encode_utf16().count() <= 200
                        && !trimmed
                            .chars()
                            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')))
                    .then(|| trimmed.to_owned())
                });
                let duration_ms = entry
                    .get("durationMs")
                    .or_else(|| entry.get("duration_ms"))
                    .and_then(Value::as_u64);
                let body = TurnItemBody::Subagent {
                    subagent_id: id.clone(),
                    origin: SubagentOrigin::ProviderNative,
                    driver: self.driver.into(),
                    provider_instance_id: self.provider_instance_id.clone(),
                    child_thread_id: None,
                    child_session_id: None,
                    model,
                    duration_ms,
                    prompt: task.into(),
                    progress: None,
                    result: (!text.is_empty()).then(|| text.chars().take(10_000).collect()),
                };
                out.push(self.emit(turn, &id, status, Some(agent.into()), body, Some(tool)));
            }
        }
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn retry_failure_is_cleared_only_by_compaction_with_a_result_and_retry() {
        for (result, will_retry, failed) in [
            (Value::Null, true, true),
            (json!({"summary":"compacted"}), false, true),
            (json!({"summary":"compacted"}), true, false),
        ] {
            let mut t =
                Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
            t.translate(
                &json!({"type":"auto_retry_end","success":false,"finalError":"exhausted"}),
                "turn",
            );
            t.translate(
                &json!({"type":"compaction_end","result":result,"willRetry":will_retry}),
                "turn",
            );
            let events = t.translate(&json!({"type":"agent_settled"}), "turn");
            let actual = events
                .iter()
                .find_map(|event| match event {
                    EngineEvent::TurnFinished { outcome, .. } => {
                        Some(matches!(outcome, TurnOutcome::Failed { .. }))
                    }
                    _ => None,
                })
                .unwrap();
            assert_eq!(actual, failed, "events: {events:?}");
        }
    }

    #[test]
    fn retries_surface_recovery_failure_and_interruption() {
        for (end, expected) in [
            ("recovered", "done"),
            ("exhausted", "failed"),
            ("interrupted", "interrupted"),
        ] {
            let mut t =
                Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
            t.translate(&json!({"type":"auto_retry_start","attempt":1,"maxAttempts":2,"delayMs":10,"errorMessage":"temporary"}), "turn");
            let mut events = Vec::new();
            match end {
                "recovered" => events.extend(t.translate(&json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"ok"}}), "turn")),
                "exhausted" => events.extend(t.translate(&json!({"type":"auto_retry_end","success":false,"finalError":"exhausted","attempt":2}), "turn")),
                _ => t.interrupt(),
            }
            events.extend(t.translate(&json!({"type":"agent_settled"}), "turn"));
            assert!(events.iter().any(|event| matches!(event, EngineEvent::ItemCompleted {item,..} if matches!(item.body, TurnItemBody::Error { retry: Some(_), .. }))));
            let outcome = events.iter().find_map(|event| match event {
                EngineEvent::TurnFinished { outcome, .. } => Some(match outcome {
                    TurnOutcome::Done => "done",
                    TurnOutcome::Failed { .. } => "failed",
                    TurnOutcome::Interrupted => "interrupted",
                }),
                _ => None,
            });
            assert_eq!(outcome, Some(expected));
        }
    }

    #[test]
    fn tool_end_uses_start_arguments_and_reports_failure() {
        let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
        t.translate(&json!({"type":"tool_execution_start","toolCallId":"call","toolName":"bash","args":{"command":"false"}}), "turn");
        let events = t.translate(&json!({"type":"tool_execution_end","toolCallId":"call","isError":true,"result":{"content":[{"type":"text","text":"failed"}]}}), "turn");
        assert!(events.iter().any(|event| matches!(event, EngineEvent::ItemCompleted { item, .. } if item.status == TurnItemStatus::Failed && matches!(&item.body, TurnItemBody::CommandExecution { input, output, .. } if input == "false" && output.as_deref() == Some("failed")))));
    }
}

#[cfg(test)]
mod no_raw_text_tests {
    use super::*;
    use goat2_contracts::ProviderFailureClass;
    use serde_json::json;

    const SECRET: &str = "sk-proj-SECRET123";

    fn run(records: &[Value]) -> Vec<EngineEvent> {
        let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
        let mut out = Vec::new();
        for record in records {
            out.extend(t.translate(record, "turn"));
        }
        out.extend(t.translate(&json!({"type":"agent_settled"}), "turn"));
        out
    }

    // Pi's error text can quote a key; no Pi error or errorMessage text reaches an event.
    #[test]
    fn pi_error_text_never_reaches_events() {
        let leak = format!("upstream said: Bearer {SECRET} was refused");
        let cases = [
            vec![
                json!({"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":leak}}),
            ],
            vec![json!({"type":"agent_error","error":leak})],
            vec![
                json!({"type":"auto_retry_start","attempt":1,"maxAttempts":2,"delayMs":1,"errorMessage":leak}),
                json!({"type":"auto_retry_end","success":true,"attempt":2}),
            ],
            vec![
                json!({"type":"auto_retry_start","attempt":1,"maxAttempts":2,"delayMs":1,"errorMessage":leak}),
                json!({"type":"auto_retry_end","success":false,"attempt":2,"finalError":leak}),
            ],
            vec![
                json!({"type":"extension_error","extensionPath":"/x/ext.ts","event":"tool_call","error":leak}),
            ],
            vec![
                json!({"type":"compaction_start","reason":"manual"}),
                json!({"type":"compaction_end","reason":"manual","result":null,"errorMessage":leak}),
            ],
            vec![
                json!({"type":"tool_execution_start","toolCallId":"sub","toolName":"subagent","args":{}}),
                json!({"type":"tool_execution_end","toolCallId":"sub","toolName":"subagent","isError":true,"result":{"details":{"results":[{"agent":"worker","task":"t","finished":true,"stopReason":"error","errorMessage":leak,"stderr":leak}]}}}),
            ],
        ];
        for records in cases {
            let events = run(&records);
            assert!(!events.is_empty(), "{records:?}");
            assert!(
                !format!("{events:?}").contains("SECRET123"),
                "{records:?} -> {events:?}"
            );
        }
    }

    fn run_as(driver: &'static str, records: &[Value]) -> Vec<EngineEvent> {
        let mut t = Translator::new(
            ThreadId::from("test"),
            "session".into(),
            driver,
            "pi".into(),
        );
        let mut out = Vec::new();
        for record in records {
            out.extend(t.translate(record, "turn"));
        }
        out
    }

    // A failed subagent tool's result is the child's error text: the parent item shows the
    // tool, its input and a fixed sentence, never that text.
    #[test]
    fn failed_subagent_parent_item_never_copies_pi_error_text() {
        for (driver, tool) in [("pi", "subagent"), ("omo", "task")] {
            let events = run_as(
                driver,
                &[
                    json!({"type":"tool_execution_start","toolCallId":"sub","toolName":tool,"args":{"task":"fix it"}}),
                    json!({"type":"tool_execution_end","toolCallId":"sub","toolName":tool,"isError":true,"result":{
                        "content":[{"type":"text","text":format!("401 Incorrect API key provided: {SECRET}")}],
                        "structuredContent":{"error":format!("Bearer {SECRET}")},
                        "details":{"results":[{"agent":"worker","task":"fix it","finished":true,"stopReason":"error","errorMessage":SECRET}]}
                    }}),
                ],
            );
            assert!(
                !format!("{events:?}").contains("SECRET123"),
                "{driver}: {events:?}"
            );
            let parent = events.iter().find_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } => match &item.body {
                    TurnItemBody::DynamicTool {
                        tool_name,
                        input,
                        output,
                        ..
                    } if tool_name.as_deref() == Some(tool) => {
                        Some((item.status.clone(), input.clone(), output.clone()))
                    }
                    _ => None,
                },
                _ => None,
            });
            let (status, input, output) =
                parent.unwrap_or_else(|| panic!("{driver}: no parent item in {events:?}"));
            assert_eq!(status, TurnItemStatus::Failed);
            assert_eq!(input, json!({"task":"fix it"}));
            assert_eq!(
                output,
                Some(Value::String(
                    "Pi sign-in required: the provider rejected the credentials.".into()
                ))
            );
        }
    }

    // An extension error is the fixed "Pi extension failed.": the extension path and event name
    // come from Pi and can carry a credential, even a short hyphenated one.
    #[test]
    fn extension_error_is_fixed_text_without_path_or_event() {
        for (path, event) in [
            ("/x/pass-1234-abcd-5678.ts", "tool_call"),
            ("/x/goat-mcp.ts", "pass-1234-abcd-5678"),
            ("/x/pass-1234-abcd-5678/index.ts", "session_start"),
            ("/x/goat-mcp.ts", "Bearer sk-proj-SECRET123"),
        ] {
            let events = run(&[
                json!({"type":"extension_error","extensionPath":path,"event":event,"error":"boom"}),
            ]);
            let text = format!("{events:?}");
            assert!(
                !text.contains("pass-1234")
                    && !text.contains("SECRET123")
                    && !text.contains("goat-mcp"),
                "{path} {event}: {events:?}"
            );
            assert!(
                events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::Error { failure, .. } if failure.message == "Pi extension failed."))),
                "{events:?}"
            );
        }
    }

    // Clear provider failures become a fixed sentence and class, as the helper's failures.ts.
    #[test]
    fn pi_model_errors_are_classified_with_fixed_text() {
        for (text, reason, class, auth) in [
            (
                format!("401 Incorrect API key provided: {SECRET}"),
                "Pi sign-in required: the provider rejected the credentials.",
                ProviderFailureClass::ProviderError,
                true,
            ),
            (
                format!("429 rate limit exceeded for {SECRET}"),
                "Pi usage limit reached.",
                ProviderFailureClass::UsageLimit,
                false,
            ),
            (
                format!("402 Payment Required: insufficient credits ({SECRET})"),
                "Pi stopped: the provider account needs billing or credits.",
                ProviderFailureClass::ProviderError,
                false,
            ),
            (
                format!("The model {SECRET}-x does not exist"),
                "Pi stopped: the selected model was not found.",
                ProviderFailureClass::ProviderError,
                false,
            ),
            (
                format!("something odd {SECRET}"),
                "Pi reported a model error.",
                ProviderFailureClass::ProviderError,
                false,
            ),
        ] {
            let events = run(&[
                json!({"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":text}}),
            ]);
            assert!(
                events.iter().any(|e| matches!(e, EngineEvent::TurnFinished { outcome: TurnOutcome::Failed { reason: r }, .. } if r == reason)),
                "{text}: {events:?}"
            );
            assert!(
                events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::Error { failure, .. } if failure.class == class && failure.message == reason))),
                "{text}: {events:?}"
            );
            assert_eq!(
                events
                    .iter()
                    .any(|e| matches!(e, EngineEvent::AuthRequired { .. })),
                auth,
                "{text}: {events:?}"
            );
            assert!(!format!("{events:?}").contains("SECRET123"));
        }
    }

    #[test]
    fn translator_redacts_split_deltas_and_tool_payloads_without_dropping_normal_text() {
        let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into())
            .with_secrets([
                "sk-ext-secret-999".to_owned(),
                "Bearer http-tok-88888".to_owned(),
                "http-tok-88888".to_owned(),
            ]);
        let mut events = Vec::new();
        // Split a secret across two text_delta chunks and leave a partial non-matching prefix ("sk") at the end.
        events.extend(t.translate(
            &json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"hello sk-ext-"}}),
            "turn",
        ));
        events.extend(t.translate(
            &json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"secret-999 and sk"}}),
            "turn",
        ));
        events.extend(t.translate(
            &json!({"type":"message_update","assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":"hello sk-ext-secret-999 and sk"}}),
            "turn",
        ));
        // Tool input + output containing external HTTP secret.
        events.extend(t.translate(
            &json!({"type":"tool_execution_start","toolCallId":"c1","toolName":"mcp__linear__search","args":{"header":"Bearer http-tok-88888"}}),
            "turn",
        ));
        events.extend(t.translate(
            &json!({"type":"tool_execution_end","toolCallId":"c1","isError":false,"result":{"content":[{"type":"text","text":"seen http-tok-88888"}],"details":{"server":"linear","tool":"search"}}}),
            "turn",
        ));
        // R2-P1-3: Early-return branches (`tool_execution_update` CommandOutput deltas and
        // `SubagentUpdate` payloads) must also flow through `apply_redaction`.
        events.extend(t.translate(
            &json!({"type":"tool_execution_start","toolCallId":"bash-1","toolName":"bash","args":{"command":"echo"}}),
            "turn",
        ));
        events.extend(t.translate(
            &json!({"type":"tool_execution_update","toolCallId":"bash-1","partialResult":{"content":[{"type":"text","text":"out sk-ext-"}]}}),
            "turn",
        ));
        events.extend(t.translate(
            &json!({"type":"tool_execution_update","toolCallId":"bash-1","partialResult":{"content":[{"type":"text","text":"out sk-ext-secret-999 done"}]}}),
            "turn",
        ));
        events.extend(t.translate(
            &json!({"type":"tool_execution_start","toolCallId":"sub-1","toolName":"subagent","args":{"agent":"worker"}}),
            "turn",
        ));
        events.extend(t.translate(
            &json!({
                "type":"tool_execution_update",
                "toolCallId":"sub-1",
                "partialResult":{
                    "content":[{"type":"text","text":"sub http-tok-88888"}],
                    "details":{
                        "results":[{
                            "agent":"worker sk-ext-secret-999",
                            "task":"check http-tok-88888",
                            "exitCode":-1,
                            "messages":[{"role":"assistant","content":[{"type":"text","text":"progress http-tok-88888"}]}]
                        }]
                    }
                }
            }),
            "turn",
        ));
        events.extend(t.translate(&json!({"type":"agent_settled"}), "turn"));

        let streamed: String = events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::TextDelta { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(streamed, "hello [redacted] and sk");

        let cmd_streamed: String = events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::ContentDelta {
                    stream_kind: ContentStreamKind::CommandOutput,
                    text,
                    ..
                } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(cmd_streamed, "out [redacted] done");
        assert!(
            events
                .iter()
                .any(|e| matches!(e, EngineEvent::SubagentUpdate { .. })),
            "expected SubagentUpdate event: {events:?}"
        );

        let serialized = format!("{events:?}");
        assert!(!serialized.contains("sk-ext-secret-999"), "{serialized}");
        assert!(!serialized.contains("http-tok-88888"), "{serialized}");
        assert!(serialized.contains("[redacted]"), "{serialized}");
    }

    #[test]
    fn screen_confirm_projects_prompt_and_reason_without_leaking_payload() {
        let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
        for detail in [
            "Tool: goat.goat_screen_run",
            "Tool: goat.goat_call (screen.run)",
        ] {
            let events = t.translate(
                &json!({
                    "type": "extension_ui_request",
                    "id": format!("req-{detail}"),
                    "method": "confirm",
                    "title": "Allow Screen tool?",
                    "message": detail
                }),
                "turn-1",
            );
            let opened = events
                .iter()
                .find_map(|event| match event {
                    EngineEvent::RequestOpened { summary, item, .. } => {
                        Some((summary.as_str(), item.as_deref()))
                    }
                    _ => None,
                })
                .expect("RequestOpened for screen confirm");
            assert_eq!(opened.0, "Screen tool");
            let item = opened.1.expect("approval item");
            match &item.body {
                TurnItemBody::ApprovalRequest {
                    prompt,
                    reason,
                    request_kind,
                    ..
                } => {
                    assert_eq!(*request_kind, ProviderRequestKind::Command);
                    assert_eq!(prompt.as_deref(), Some("Screen tool"));
                    assert_eq!(reason.as_deref(), Some(detail));
                }
                other => panic!("expected ApprovalRequest, got {other:?}"),
            }
            let serialized = format!("{events:?}");
            assert!(!serialized.contains("code"));
            assert!(!serialized.contains("invocationToken"));
        }
    }

    #[test]
    fn pi_edit_diff_and_write_content_emit_live_inline_diffs() {
        let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
        // 1. Pi edit returning details.diff (native Pi field)
        let _ = t.translate(
            &json!({
                "type": "tool_execution_start",
                "toolCallId": "call-edit",
                "toolName": "edit",
                "args": { "path": "src/lib.rs" }
            }),
            "turn-1",
        );
        let edit_events = t.translate(
            &json!({
                "type": "tool_execution_end",
                "toolCallId": "call-edit",
                "toolName": "edit",
                "isError": false,
                "result": {
                    "content": [{ "type": "text", "text": "Updated src/lib.rs" }],
                    "details": { "diff": "@@ -1 +1 @@\n-old\n+new\n" }
                }
            }),
            "turn-1",
        );
        let edit_item = edit_events
            .iter()
            .find_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } => Some(item),
                _ => None,
            })
            .expect("edit ItemCompleted");
        assert!(
            matches!(
                &edit_item.body,
                TurnItemBody::FileChange {
                    diff_str: Some(d),
                    ..
                } if d == "@@ -1 +1 @@\n-old\n+new\n"
            ),
            "Pi edit details.diff must populate diff_str: {:?}",
            edit_item.body
        );

        // 2. Pi write creating a new file with args.content synthesizes a unified patch
        let _ = t.translate(
            &json!({
                "type": "tool_execution_start",
                "toolCallId": "call-write",
                "toolName": "write",
                "args": { "path": "notes/new.md", "content": "# Hello\nWorld\n" }
            }),
            "turn-1",
        );
        let write_events = t.translate(
            &json!({
                "type": "tool_execution_end",
                "toolCallId": "call-write",
                "toolName": "write",
                "isError": false,
                "result": {
                    "content": [{ "type": "text", "text": "Wrote notes/new.md" }],
                    "details": {}
                }
            }),
            "turn-1",
        );
        let write_item = write_events
            .iter()
            .find_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } => Some(item),
                _ => None,
            })
            .expect("write ItemCompleted");
        assert!(
            matches!(
                &write_item.body,
                TurnItemBody::FileChange {
                    additions: Some(2),
                    deletions: Some(0),
                    patch: Some(p),
                    patch_omitted: None,
                    ..
                } if p.contains("diff --git a/notes/new.md b/notes/new.md")
                    && p.contains("+# Hello\n+World")
            ),
            "Pi write must synthesize unified patch: {:?}",
            write_item.body
        );
    }

    #[test]
    fn pi_subagent_projects_model_and_duration_ms() {
        let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
        let events = t.translate(
            &json!({
                "type": "tool_execution_end",
                "toolCallId": "tc-sub-1",
                "toolName": "subagent",
                "isError": false,
                "result": {
                    "details": {
                        "results": [
                            {
                                "agent": "scout",
                                "task": "Inspect files",
                                "model": "gpt-5.4-mini",
                                "durationMs": 12345,
                                "exitCode": 0,
                                "messages": [
                                    { "role": "assistant", "content": [{ "type": "text", "text": "All clear." }] }
                                ]
                            }
                        ]
                    }
                }
            }),
            "turn-1",
        );
        let sub = events
            .iter()
            .find_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } => match &item.body {
                    TurnItemBody::Subagent {
                        model,
                        duration_ms,
                        result,
                        ..
                    } => Some((model.clone(), *duration_ms, result.clone())),
                    _ => None,
                },
                _ => None,
            })
            .expect("subagent ItemCompleted");
        assert_eq!(sub.0.as_deref(), Some("gpt-5.4-mini"));
        assert_eq!(sub.1, Some(12_345));
        assert_eq!(sub.2.as_deref(), Some("All clear."));
    }

    #[test]
    fn pi_usage_limit_auto_retry_emits_usage_limited_event() {
        let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
        let events = t.translate(
            &json!({
                "type": "auto_retry_start",
                "attempt": 1,
                "maxAttempts": 5,
                "delayMs": 3000,
                "errorMessage": "429 Too Many Requests: usage limit exceeded"
            }),
            "turn-ul",
        );
        assert!(
            events.iter().any(|e| matches!(
                e,
                EngineEvent::UsageLimited {
                    turn_id: Some(turn),
                    message,
                    ..
                } if turn == "turn-ul" && message == "Pi usage limit reached."
            )),
            "expected UsageLimited from Pi auto_retry_start: {events:?}"
        );
    }
}
