//! Compact tool-call metadata: what a timeline row needs from a tool's result (thread and task
//! links, rollback markers, link counts, an html-render page, an MCP App, a settle outcome), and
//! nothing else of the result.
//!
//! Port of GOAT v1 @ 916b5ccc1b2 `packages/shared/src/toolOutput.ts` (`compactDynamicToolOutput`
//! :218-293, `readResult` :148-209, `toolOutputSettle` :69-133, `mcpToolResultOutput` :418-434,
//! `readToolOutputImage` :375-407), `packages/shared/src/htmlRender.ts` (`readHtmlRenderReference`
//! :40-80, `clampHtmlRenderHeight` :142-144) and `packages/shared/src/mcpApp.ts` (`readMcpAppReference`
//! and its CSP and permission readers :58-135). v1 kept a tool's whole output in its database and
//! sent this compact form on the wire; GOAT 2 keeps this form on the item
//! (`TurnItemBody::DynamicTool`) and the output itself, redacted and capped at
//! [crate::limits::TOOL_OUTPUT_BLOB_MAX_BYTES], in the item's blob (`ItemCompleted.blob`); only
//! lines written before that re-read the output from the engine when a row is expanded.
//!
//! Every engine calls [compact_dynamic_tool_output] on the output v1 would have stored for the
//! item, so all drivers keep the same keys. The result is plain JSON in v1's shape
//! (`CompactToolOutput`, toolOutput.ts:42-57).
//!
//! Differences from v1:
//! - Size (lane C decision): v1's drops (threads, threadId, status, the app's CSP, the app) do not
//!   always bring the result under [MAX_METADATA_BYTES]; the other ids, the nested thread id, the
//!   page and the settle reason are never dropped, so a hostile result can stay at ~13 KB. The
//!   contract refuses `outputMeta` over the bound on read, write and append, so here a result
//!   still over it after v1's drops is no metadata at all: the row shows as a plain tool row and
//!   its output stays readable through get_turn_item.
//! - JSON text JavaScript reads but serde_json refuses gives no metadata (like any unreadable
//!   text): lone surrogate escapes, nesting deeper than 128 levels, and a number out of f64's range
//!   (`{"threadId":"t1","n":1e400}` keeps `threadId` in v1).
//! - A title or settle reason cut at its UTF-16 limit inside a surrogate pair (an ordinary emoji at
//!   the 200th unit of a title) ends before the pair; v1 keeps the lone half.

use std::sync::LazyLock;

use serde_json::{Map, Value, json};

use crate::card::ThreadKind;
use crate::serde_util::is_ecmascript_whitespace;
use crate::tool_output_meta::{CompactThreadEntry, CompactToolOutput};

/// v1 MAX_METADATA_BYTES (toolOutput.ts:21): the most compact metadata a tool item keeps (the
/// contract's one constant).
pub use crate::tool_output_meta::COMPACT_TOOL_OUTPUT_MAX_BYTES as MAX_METADATA_BYTES;
/// v1 GOAT_MCP_APP_OUTPUT_KEY (packages/contracts/src/legacyT3Names.ts:182).
pub const MCP_APP_OUTPUT_KEY: &str = "goatMcpApp";
/// v1 LEGACY_MCP_APP_OUTPUT_KEY (legacyT3Names.ts:181), read but never written.
pub const LEGACY_MCP_APP_OUTPUT_KEY: &str = "t3McpApp";
/// v1 HTML_RENDER_MAX_TITLE_LENGTH, HTML_RENDER_MIN_HEIGHT, HTML_RENDER_MAX_HEIGHT (htmlRender.ts:19-21).
pub const HTML_RENDER_MAX_TITLE_LENGTH: usize = 200;
pub const HTML_RENDER_MIN_HEIGHT: f64 = 80.0;
pub const HTML_RENDER_MAX_HEIGHT: f64 = 2_000.0;
/// v1 MCP_APP_RESOURCE_SCHEME (mcpApp.ts:7).
pub const MCP_APP_RESOURCE_SCHEME: &str = "ui://";

// toolOutput.ts:20-28
const MAX_PARSED_BYTES: usize = 16_384;
const MAX_ID_LENGTH: usize = 256;
const MAX_THREADS: usize = 100;
const MAX_CONTENT_BLOCKS: usize = 32;
const MAX_ENVELOPE_DEPTH: usize = 4;
const MAX_ENVELOPE_NODES: i64 = 128;
const TERMINAL_OUTPUT_MARKER: &str = "\nCommand output:\n";
// toolOutput.ts:63-67
const SETTLE_PREFIX: &str = "Notification settle: ";
const MAX_SETTLE_TEXTS: usize = 32;
const MAX_SETTLE_OUTCOME: usize = 32;
const MAX_SETTLE_REASON: usize = 640;
// htmlRender.ts:38
// mcpApp.ts:28-31
const MAX_DOMAINS: usize = 32;
const MAX_DOMAIN_LENGTH: usize = 256;
const MAX_NAME_LENGTH: usize = 256;
const MAX_RESOURCE_URI_LENGTH: usize = 4_096;
// chatAttachment.ts:18-23 (PROVIDER_SEND_TURN_SUPPORTED_IMAGE_MIME_TYPES)
const IMAGE_MIME_TYPES: [&str; 4] = ["image/gif", "image/jpeg", "image/png", "image/webp"];

static SETTLE_SUMMARY: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"^Notification settle: ([a-z_]{1,32}) \(([A-Za-z0-9_:,]{0,640})\)")
        .expect("settle summary pattern")
});
// mcpApp.ts:58 DOMAIN_PATTERN; JavaScript's /i folds ASCII letters only, as (?i-u) does.
static DOMAIN_PATTERN: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"(?i-u)^(?:https?|wss?)://(?:\*\.)?[a-z0-9-]+(?:\.[a-z0-9-]+)*(?::[0-9]{1,5})?$",
    )
    .expect("domain pattern")
});

/// JavaScript `string.length`.
fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// JavaScript `string.slice(0, units)`, ending before a surrogate pair it would split.
fn utf16_prefix(s: &str, units: usize) -> &str {
    let mut used = 0;
    for (at, c) in s.char_indices() {
        used += c.len_utf16();
        if used > units {
            return &s[..at];
        }
    }
    s
}

/// JavaScript `trim()` / `trimStart()`.
fn js_trim(s: &str) -> &str {
    s.trim_matches(is_ecmascript_whitespace)
}

/// effect `Predicate.isObject`: objects and arrays.
fn is_object(value: &Value) -> bool {
    value.is_object() || value.is_array()
}

/// A named property (arrays have none that these readers use).
fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object()?.get(key)
}

/// The left side of JavaScript's `??`: present and not null.
fn present(value: Option<&Value>) -> Option<&Value> {
    value.filter(|v| !v.is_null())
}

fn as_str(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

/// JavaScript `Number.isInteger`, as the integer.
fn integer(value: &Value) -> Option<f64> {
    let n = value.as_f64()?;
    (n.is_finite() && n.fract() == 0.0).then_some(n)
}

fn number_value(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0 {
        Value::from(n as i64)
    } else {
        Value::from(n)
    }
}

struct Budget {
    remaining_bytes: usize,
    remaining_nodes: i64,
    exceeded: bool,
}

struct Envelope {
    data: Option<Map<String, Value>>,
    failed: bool,
}

const NOTHING: Envelope = Envelope {
    data: None,
    failed: false,
};

/// v1 isOkEnvelope (toolOutput.ts:138-146): goat_call's printed envelope.
fn is_ok_envelope(value: &Map<String, Value>) -> bool {
    value.get("status").and_then(Value::as_str) == Some("ok")
        && value.contains_key("value")
        && value
            .keys()
            .all(|k| matches!(k.as_str(), "status" | "value" | "meta"))
}

/// v1 readResult (toolOutput.ts:148-209): the first result data through MCP, ACP, Cursor and
/// goat_call envelopes and JSON text, with any explicit failure marker, within the budget.
fn read_result(value: Option<&Value>, budget: &mut Budget, depth: usize) -> Envelope {
    if depth > MAX_ENVELOPE_DEPTH {
        budget.exceeded = true;
        return NOTHING;
    }
    let nodes = budget.remaining_nodes;
    budget.remaining_nodes -= 1;
    if nodes <= 0 {
        budget.exceeded = true;
        return NOTHING;
    }
    match value {
        Some(Value::String(text)) => {
            if utf16_len(text) > budget.remaining_bytes || text.len() > budget.remaining_bytes {
                budget.exceeded = true;
                return NOTHING;
            }
            budget.remaining_bytes -= text.len();
            match serde_json::from_str::<Value>(crate::untrusted::untrusted_tool_json_text(text)) {
                Ok(parsed) => read_result(Some(&parsed), budget, depth + 1),
                Err(_) => NOTHING,
            }
        }
        Some(Value::Array(blocks)) => {
            if blocks.len() > MAX_CONTENT_BLOCKS {
                budget.exceeded = true;
                return NOTHING;
            }
            let mut data = None;
            let mut failed = false;
            for block in blocks {
                let text = if is_object(block) {
                    get(block, "text")
                } else {
                    None
                };
                let next = match text {
                    Some(t) if is_object(t) => present(get(t, "text")).or(Some(t)),
                    other => other,
                };
                let result = read_result(next, budget, depth + 1);
                if data.is_none() {
                    data = result.data;
                }
                failed |= result.failed;
                if budget.exceeded {
                    break;
                }
            }
            Envelope { data, failed }
        }
        Some(Value::Object(object)) => {
            if is_ok_envelope(object) {
                return read_result(object.get("value"), budget, depth + 1);
            }
            let failed = object.get("isError") == Some(&Value::Bool(true))
                || object.get("is_error") == Some(&Value::Bool(true))
                || as_str(object.get("_tag")) == Some("OrchestratorMcpFailure")
                || present(object.get("error")).is_some();
            let terminal = as_str(object.get("output")).unwrap_or("");
            let tail = terminal
                .find(TERMINAL_OUTPUT_MARKER)
                .map(|at| Value::String(terminal[at + TERMINAL_OUTPUT_MARKER.len()..].to_owned()));
            let content = present(object.get("structuredContent"))
                .or(present(object.get("content")))
                .or(tail.as_ref());
            match content {
                Some(content) => {
                    let nested = read_result(Some(content), budget, depth + 1);
                    Envelope {
                        data: nested.data,
                        failed: failed || nested.failed,
                    }
                }
                None => Envelope {
                    data: Some(object.clone()),
                    failed,
                },
            }
        }
        _ => NOTHING,
    }
}

/// v1 boundedId (toolOutput.ts:211-216).
fn bounded_id(value: Option<&Value>) -> Option<String> {
    let s = as_str(value)?;
    (utf16_len(s) <= MAX_ID_LENGTH && !js_trim(s).is_empty()).then(|| s.to_owned())
}

/// GOAT 2: a machine name as a result wrote it (`host`), kept whole or not at all: at most
/// [MAX_NAME_LENGTH] UTF-16 units, not blank, no control or line-separator characters (the
/// `MachineRef.name` rule), so a name is never clipped into another machine's.
fn machine_name(value: Option<&Value>) -> Option<String> {
    let s = as_str(value)?;
    let control = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    (utf16_len(s) <= MAX_NAME_LENGTH && !js_trim(s).is_empty() && !s.contains(control))
        .then(|| s.to_owned())
}

/// GOAT 2: the machine a thread-launching result names (`host`, `peerNodeId`), copied onto `row`.
fn copy_target_machine(data: &Map<String, Value>, row: &mut Map<String, Value>) {
    if let Some(name) = machine_name(data.get("host")) {
        row.insert("host".into(), Value::String(name));
    }
    if let Some(node) = bounded_id(data.get("peerNodeId")) {
        row.insert("peerNodeId".into(), Value::String(node));
    }
}

/// JavaScript `Number.isSafeInteger`.
fn safe_integer(value: Option<&Value>) -> Option<Value> {
    let n = integer(value?)?;
    (n.abs() <= 9_007_199_254_740_991.0).then(|| Value::from(n as i64))
}

fn bounded_text(value: Option<&Value>, max_chars: usize) -> Option<String> {
    let raw = as_str(value)?.trim();
    if raw.is_empty() {
        return None;
    }
    let truncated: String = raw.chars().take(max_chars).collect();
    Some(truncated)
}

fn read_media_gen_ref(data: &Map<String, Value>) -> Option<Value> {
    let obj = data.get("mediaGen").and_then(Value::as_object)?;
    let kind = bounded_text(obj.get("kind"), 32)?;
    let mut out = Map::new();
    out.insert("kind".into(), Value::String(kind));
    for (key, limit) in [
        ("jobId", 128),
        ("operation", 48),
        ("provider", 64),
        ("model", 128),
        ("attachmentId", 128),
        ("savedPath", 1024),
        ("mimeType", 128),
        ("sha256", 128),
        ("prompt", 512),
        ("revisedPrompt", 512),
        ("aspectRatio", 32),
        ("status", 48),
    ] {
        if let Some(v) = bounded_text(obj.get(key), limit) {
            out.insert(key.into(), Value::String(v));
        }
    }
    for key in [
        "width",
        "height",
        "durationMs",
        "referenceCount",
        "keyframeCount",
    ] {
        if let Some(n) = safe_integer(obj.get(key)) {
            out.insert(key.into(), n);
        }
    }
    Some(Value::Object(out))
}

/// v1 compactDynamicToolOutput (toolOutput.ts:218-293): the compact metadata of a tool's output
/// (the value v1 stored on the item), at most [MAX_METADATA_BYTES] as compact JSON; None when it
/// has none or when it is still over the bound after v1's drops (a GOAT 2 difference).
pub fn compact_dynamic_tool_output(value: Option<&Value>) -> Option<Value> {
    let mut budget = Budget {
        remaining_bytes: MAX_PARSED_BYTES,
        remaining_nodes: MAX_ENVELOPE_NODES,
        exceeded: false,
    };
    let result = read_result(value, &mut budget, 0);
    let mut output = Map::new();
    if result.failed {
        output.insert("isError".into(), Value::Bool(true));
    }
    if let Some(settle) = tool_output_settle(value) {
        output.insert("settle".into(), settle);
    }
    let data = if budget.exceeded { None } else { result.data };
    if let Some(data) = data {
        for key in ["threadId", "messageId", "taskId", "scheduledTaskId"] {
            if let Some(id) = bounded_id(data.get(key)) {
                output.insert(key.into(), Value::String(id));
            }
        }
        copy_target_machine(&data, &mut output);
        if as_str(data.get("status")) == Some("rolled_back") {
            output.insert("status".into(), "rolled_back".into());
        }
        for key in ["linkedCount", "unlinkedCount"] {
            if let Some(count) = safe_integer(data.get(key)) {
                output.insert(key.into(), count);
            }
        }
        if let Some(page) = read_html_render_reference(data.get("htmlRender")) {
            output.insert("htmlRender".into(), page);
        }
        let app = read_mcp_app_reference(data.get(MCP_APP_OUTPUT_KEY))
            .or_else(|| read_mcp_app_reference(data.get(LEGACY_MCP_APP_OUTPUT_KEY)));
        if let Some(app) = app {
            output.insert(MCP_APP_OUTPUT_KEY.into(), app);
        }
        let nested = data
            .get("thread")
            .filter(|t| is_object(t))
            .and_then(|t| bounded_id(get(t, "threadId")));
        if let Some(thread_id) = nested {
            output.insert("thread".into(), json!({ "threadId": thread_id }));
        }
        if let Some(Value::Array(entries)) = data.get("threads") {
            let mut complete = entries.len() <= MAX_THREADS;
            let mut threads = Vec::new();
            if complete {
                for entry in entries {
                    if !is_object(entry) {
                        complete = false;
                        break;
                    }
                    let thread_id = bounded_id(get(entry, "threadId"));
                    let rolled_back = as_str(get(entry, "status")) == Some("rolled_back");
                    if thread_id.is_none() && !rolled_back {
                        complete = false;
                        break;
                    }
                    let mut row = Map::new();
                    if let Some(id) = thread_id {
                        row.insert("threadId".into(), Value::String(id));
                    }
                    if rolled_back {
                        row.insert("status".into(), "rolled_back".into());
                    }
                    if let Some(entry) = entry.as_object() {
                        copy_target_machine(entry, &mut row);
                    }
                    threads.push(Value::Object(row));
                }
            }
            if complete {
                output.insert("threads".into(), Value::Array(threads));
            } else {
                // Partial batches or top-level ids make the summary parser report a false creation count.
                output.remove("threadId");
                output.remove("status");
            }
        }
        if let Some(inner_calls) = read_inner_calls(data.get("innerCalls")) {
            let total = safe_integer(data.get("innerCallsTotal"))
                .or_else(|| Some(Value::from(inner_calls.len() as u64)));
            output.insert("innerCalls".into(), Value::Array(inner_calls));
            if let Some(total) = total {
                output.insert("innerCallsTotal".into(), total);
            }
        }
        if let Some(screen_run) = read_screen_run_meta(data.get("screenRun")) {
            output.insert("screenRun".into(), screen_run);
        }
        if let Some(artifact) = read_artifact_ref(&data) {
            output.insert("artifact".into(), artifact);
        }
        if let Some(media_gen) = read_media_gen_ref(&data) {
            output.insert("mediaGen".into(), media_gen);
        }
    }
    let oversized = |output: &Map<String, Value>| {
        serde_json::to_vec(output).map_or(true, |bytes| bytes.len() > MAX_METADATA_BYTES)
    };
    if oversized(&output) && output.contains_key("innerCalls") {
        // First shed verbose per-call summaries, then truncate trailing rows while keeping total.
        if let Some(Value::Array(calls)) = output.get_mut("innerCalls") {
            for call in calls.iter_mut() {
                if let Some(obj) = call.as_object_mut() {
                    obj.remove("argsSummary");
                    obj.remove("summary");
                }
            }
        }
        while oversized(&output) {
            let Some(Value::Array(calls)) = output.get_mut("innerCalls") else {
                break;
            };
            if calls.is_empty() {
                output.remove("innerCalls");
                break;
            }
            calls.pop();
        }
    }
    if oversized(&output) {
        output.remove("threads");
        output.remove("threadId");
        output.remove("status");
        output.remove("host");
        output.remove("peerNodeId");
    }
    let has_csp = output
        .get(MCP_APP_OUTPUT_KEY)
        .and_then(|app| get(app, "csp"))
        .is_some();
    if has_csp
        && oversized(&output)
        && let Some(Value::Object(app)) = output.get_mut(MCP_APP_OUTPUT_KEY)
    {
        app.remove("csp");
    }
    if oversized(&output) {
        output.remove(MCP_APP_OUTPUT_KEY);
    }
    // GOAT 2 (see the module doc): still over the bound after v1's drops is no metadata.
    if oversized(&output) {
        return None;
    }
    (!output.is_empty()).then_some(Value::Object(output))
}

/// [compact_dynamic_tool_output] as `TurnItemBody::DynamicTool.output_meta`, or None when the output has
/// no metadata. The reader writes only keys and shapes [CompactToolOutput] reads
/// (tests/tool_output.rs converts every ported case and checks the round trip), so a failed
/// conversion is a bug between the two, never input; it keeps no metadata rather than a guess.
pub fn compact_tool_output(value: Option<&Value>) -> Option<Box<CompactToolOutput>> {
    serde_json::from_value(compact_dynamic_tool_output(value)?)
        .ok()
        .map(Box::new)
}

/// GOAT 2: the thread a `thread.send` reached and what it was told, as the result names them, or None
/// for a failed, unreadable or older result (one that names only ids). The caller checks that the
/// call is GOAT's own (`is_thread_send_tool_call`). Labels and preview are as the result wrote them:
/// the thread store removes secrets and shortens them before a line keeps them.
pub fn thread_send_entry(output: &Value) -> Option<CompactThreadEntry> {
    let mut budget = Budget {
        remaining_bytes: MAX_PARSED_BYTES,
        remaining_nodes: MAX_ENVELOPE_NODES,
        exceeded: false,
    };
    let result = read_result(Some(output), &mut budget, 0);
    if result.failed || budget.exceeded {
        return None;
    }
    let data = result.data?;
    let text = |key: &str| as_str(data.get(key)).map(str::to_owned);
    let entry = CompactThreadEntry {
        thread_id: Some(bounded_id(data.get("threadId"))?),
        status: None,
        host: machine_name(data.get("host")),
        peer_node_id: bounded_id(data.get("peerNodeId")),
        message_id: bounded_id(data.get("messageId")),
        title: text("title"),
        thread_kind: data
            .get("targetKind")
            .and_then(|kind| serde_json::from_value::<ThreadKind>(kind.clone()).ok())
            .filter(ThreadKind::is_known),
        bot_id: bounded_id(data.get("targetBotId")),
        bot_name: text("targetBotName"),
        message_preview: text("messagePreview"),
        extra: Default::default(),
    };
    (entry.title.is_some()
        || entry.thread_kind.is_some()
        || entry.bot_id.is_some()
        || entry.bot_name.is_some()
        || entry.message_preview.is_some())
    .then_some(entry)
}

fn single_line_bounded(value: Option<&Value>, max_chars: usize) -> Option<String> {
    let raw = as_str(value)?;
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains([
            '\r', '\n', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
        ])
    {
        return None;
    }
    let clipped: String = trimmed.chars().take(max_chars).collect();
    (!clipped.is_empty()).then_some(clipped)
}

fn ascii_token(value: Option<&Value>, max_len: usize) -> Option<String> {
    let raw = as_str(value)?.trim();
    if raw.is_empty()
        || raw.len() > max_len
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
    {
        return None;
    }
    Some(raw.to_owned())
}

fn non_negative_integer(value: Option<&Value>) -> Option<Value> {
    let n = integer(value?)?;
    (0.0..=9_007_199_254_740_991.0)
        .contains(&n)
        .then(|| Value::from(n as u64))
}

fn read_inner_calls(value: Option<&Value>) -> Option<Vec<Value>> {
    let entries = value?.as_array()?;
    let mut out = Vec::new();
    for entry in entries.iter().take(64) {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let Some(path) = single_line_bounded(obj.get("path"), 128) else {
            continue;
        };
        let Some(status) = as_str(obj.get("status")).filter(|s| {
            matches!(
                *s,
                "running" | "completed" | "failed" | "needs_human" | "stopped"
            )
        }) else {
            continue;
        };
        let mut row = Map::new();
        row.insert("path".into(), Value::String(path));
        row.insert("status".into(), Value::String(status.to_owned()));
        if let Some(args) = single_line_bounded(obj.get("argsSummary"), 160) {
            row.insert("argsSummary".into(), Value::String(args));
        }
        if let Some(duration) = non_negative_integer(obj.get("durationMs")) {
            row.insert("durationMs".into(), duration);
        }
        if let Some(summary) = single_line_bounded(obj.get("summary"), 160) {
            row.insert("summary".into(), Value::String(summary));
        }
        if let Some(code) = ascii_token(obj.get("errorCode"), 64) {
            row.insert("errorCode".into(), Value::String(code));
        }
        if let Some(Value::Bool(parallel)) = obj.get("parallel") {
            row.insert("parallel".into(), Value::Bool(*parallel));
        }
        out.push(Value::Object(row));
    }
    (!out.is_empty()).then_some(out)
}

/// GOAT 2: the artifact an artifact path answered with (`{artifact, version, replayed}` from
/// artifact.create / update / promote / restore, `{artifact, ...}` from read and delete), as
/// `{artifactId, version, kind?, title?}`. The id must be `art_` and 32 lowercase hex digits; the
/// version is `version.version`, else the artifact's `latestVersion`.
fn read_artifact_ref(data: &Map<String, Value>) -> Option<Value> {
    let artifact = data.get("artifact").filter(|a| is_object(a))?;
    let id = as_str(get(artifact, "artifactId"))?;
    let well_formed = id.len() == 36
        && id.starts_with("art_")
        && id[4..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !well_formed {
        return None;
    }
    let version = data
        .get("version")
        .filter(|v| is_object(v))
        .and_then(|v| non_negative_integer(get(v, "version")))
        .or_else(|| non_negative_integer(get(artifact, "latestVersion")))?;
    let mut row = Map::new();
    row.insert("artifactId".into(), Value::String(id.to_owned()));
    row.insert("version".into(), version);
    if let Some(kind) = ascii_token(get(artifact, "kind"), 32) {
        row.insert("kind".into(), Value::String(kind));
    }
    if let Some(title) = single_line_bounded(get(artifact, "title"), HTML_RENDER_MAX_TITLE_LENGTH) {
        row.insert("title".into(), Value::String(title));
    }
    Some(Value::Object(row))
}

fn read_screen_run_meta(value: Option<&Value>) -> Option<Value> {
    let obj = value?.as_object()?;
    let mut out = Map::new();
    if let Some(cell_id) = bounded_id(obj.get("cellId")) {
        out.insert("cellId".into(), Value::String(cell_id));
    }
    if let Some(title) = crate::turn_item::validate_safe_cell_title_str(as_str(obj.get("title"))) {
        out.insert("title".into(), Value::String(title));
    }
    if let Some(status) = as_str(obj.get("status")).filter(|s| {
        matches!(
            *s,
            "running" | "completed" | "failed" | "stopped" | "deadline" | "resource_exhausted"
        )
    }) {
        out.insert("status".into(), Value::String(status.to_owned()));
    }
    if let Some(action) = as_str(obj.get("action"))
        .filter(|a| matches!(*a, "observe" | "open" | "launch" | "input" | "mixed"))
    {
        out.insert("action".into(), Value::String(action.to_owned()));
    }
    if let Some(count) = non_negative_integer(obj.get("actionCount")) {
        out.insert("actionCount".into(), count);
    }
    if let Some(duration) = non_negative_integer(obj.get("durationMs")) {
        out.insert("durationMs".into(), duration);
    }
    if let Some(waited) = non_negative_integer(obj.get("waitedMs")) {
        out.insert("waitedMs".into(), waited);
    }
    if let Some(Value::Array(steps)) = obj.get("steps") {
        let kept: Vec<Value> = steps
            .iter()
            .filter_map(|s| ascii_token(Some(s), 40).map(Value::String))
            .take(16)
            .collect();
        if !kept.is_empty() {
            out.insert("steps".into(), Value::Array(kept));
        }
    }
    if let Some(Value::Array(targets)) = obj.get("targets") {
        let mut kept = Vec::new();
        for target in targets.iter().take(4) {
            let Some(t_obj) = target.as_object() else {
                continue;
            };
            let Some(kind) = as_str(t_obj.get("kind")).filter(|k| matches!(*k, "app" | "tab"))
            else {
                continue;
            };
            let Some(label) = single_line_bounded(t_obj.get("label"), 80) else {
                continue;
            };
            let mut row = Map::new();
            row.insert("kind".into(), Value::String(kind.to_owned()));
            row.insert("label".into(), Value::String(label));
            if let Some(bundle_id) = ascii_token(t_obj.get("bundleId"), 128) {
                row.insert("bundleId".into(), Value::String(bundle_id));
            }
            kept.push(Value::Object(row));
        }
        if !kept.is_empty() {
            out.insert("targets".into(), Value::Array(kept));
        }
    }
    if let Some(code) = ascii_token(obj.get("errorCode"), 64) {
        out.insert("errorCode".into(), Value::String(code));
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// v1 settleRecord (toolOutput.ts:69-87).
fn settle_record(value: Option<&Value>, depth: usize) -> Option<Value> {
    let value = value.filter(|v| is_object(v))?;
    if depth > MAX_ENVELOPE_DEPTH {
        return None;
    }
    if let Some(settle) = get(value, "settle").filter(|s| is_object(s))
        && let Some(outcome) = as_str(get(settle, "outcome"))
        && utf16_len(outcome) <= MAX_SETTLE_OUTCOME
    {
        let reason =
            as_str(get(settle, "reason")).map_or("", |r| utf16_prefix(r, MAX_SETTLE_REASON));
        return Some(json!({ "outcome": outcome, "reason": reason }));
    }
    ["structuredContent", "result", "value"]
        .into_iter()
        .find_map(|key| settle_record(get(value, key), depth + 1))
}

/// v1 resultTexts (toolOutput.ts:89-103).
fn result_texts<'a>(value: Option<&'a Value>, texts: &mut Vec<&'a str>, depth: usize) {
    if depth > MAX_ENVELOPE_DEPTH || texts.len() >= MAX_SETTLE_TEXTS {
        return;
    }
    match value {
        Some(Value::String(text)) => texts.push(text),
        Some(Value::Array(entries)) => {
            for entry in entries.iter().take(MAX_CONTENT_BLOCKS) {
                result_texts(Some(entry), texts, depth + 1);
            }
        }
        Some(object @ Value::Object(_)) => {
            let text = match get(object, "text") {
                Some(t) if is_object(t) => get(t, "text"),
                other => other,
            };
            if let Some(text @ Value::String(_)) = text {
                result_texts(Some(text), texts, depth + 1);
            }
            for key in ["content", "result", "value"] {
                if let Some(nested) = get(object, key) {
                    result_texts(Some(nested), texts, depth + 1);
                }
            }
        }
        _ => {}
    }
}

/// v1 toolOutputSettle (toolOutput.ts:111-133): the outcome of a computer-use settle wait, from
/// its structured fields, a folded JSON text block or the helper's summary line.
pub fn tool_output_settle(value: Option<&Value>) -> Option<Value> {
    if let Some(direct) = settle_record(value, 0) {
        return Some(direct);
    }
    let mut texts = Vec::new();
    result_texts(value, &mut texts, 0);
    for text in texts {
        let mut from = 0;
        while let Some(found) = text[from..].find(SETTLE_PREFIX) {
            let at = from + found;
            from = at + 1;
            // The same words inside a sample (a window title) are not the helper's line.
            if at > 0 && text.as_bytes()[at - 1] != b'\n' {
                continue;
            }
            if let Some(summary) = SETTLE_SUMMARY.captures(&text[at..]) {
                let reason = summary.get(2).map_or("", |m| m.as_str());
                return Some(json!({ "outcome": &summary[1], "reason": reason }));
            }
        }
        let text = crate::untrusted::untrusted_tool_json_text(text);
        if utf16_len(text) > MAX_PARSED_BYTES
            || !text
                .trim_start_matches(is_ecmascript_whitespace)
                .starts_with('{')
        {
            continue;
        }
        if let Ok(parsed) = serde_json::from_str::<Value>(text)
            && let Some(folded) = settle_record(Some(&parsed), 0)
        {
            return Some(folded);
        }
    }
    None
}

/// v1 clampHtmlRenderHeight (htmlRender.ts:142-144).
pub fn clamp_html_render_height(height: f64) -> f64 {
    // Math.round: halves round up. Compared on the fraction, which is exact, so no sum rounds a
    // value just under a half (80.49999999999999) up as height + 0.5 would.
    let floor = height.floor();
    let rounded = if height - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    };
    rounded.clamp(HTML_RENDER_MIN_HEIGHT, HTML_RENDER_MAX_HEIGHT)
}

/// Clean-slate `readHtmlRenderReference`: a kept html-render widget (`height` and `mode` optional).
pub fn read_html_render_reference(value: Option<&Value>) -> Option<Value> {
    let value = value?;
    let attachment_id = as_str(get(value, "attachmentId"))
        .filter(|id| !id.is_empty() && utf16_len(id) <= MAX_ID_LENGTH)?;
    let title = as_str(get(value, "title"))?;
    let title = utf16_prefix(js_trim(title), HTML_RENDER_MAX_TITLE_LENGTH);
    let mut page = Map::new();
    page.insert("attachmentId".into(), attachment_id.into());
    page.insert(
        "title".into(),
        if title.is_empty() { "HTML" } else { title }.into(),
    );
    if let Some(raw_height) = get(value, "height") {
        let height = raw_height.as_f64()?;
        page.insert(
            "height".into(),
            number_value(clamp_html_render_height(height)),
        );
    }
    if let Some(raw_mode) = get(value, "mode") {
        match as_str(Some(raw_mode)) {
            Some("wide") => {
                page.insert("mode".into(), "wide".into());
            }
            Some("inline") => {}
            _ => return None,
        }
    }
    Some(Value::Object(page))
}

/// v1 readDomains (mcpApp.ts:60-71).
fn read_domains(value: Option<&Value>) -> Option<Value> {
    let entries = value?.as_array()?;
    let domains: Vec<Value> = entries
        .iter()
        .filter_map(Value::as_str)
        .filter(|d| utf16_len(d) <= MAX_DOMAIN_LENGTH && DOMAIN_PATTERN.is_match(d))
        .take(MAX_DOMAINS)
        .map(Value::from)
        .collect();
    (!domains.is_empty()).then_some(Value::Array(domains))
}

/// v1 readMcpAppCsp (mcpApp.ts:73-91): only origins that cannot widen the policy.
pub fn read_mcp_app_csp(value: Option<&Value>) -> Option<Value> {
    let value = value.filter(|v| is_object(v))?;
    let mut csp = Map::new();
    for key in [
        "connectDomains",
        "resourceDomains",
        "frameDomains",
        "baseUriDomains",
    ] {
        if let Some(domains) = read_domains(get(value, key)) {
            csp.insert(key.into(), domains);
        }
    }
    (!csp.is_empty()).then_some(Value::Object(csp))
}

/// v1 readMcpAppPermissions (mcpApp.ts:95-102).
fn read_mcp_app_permissions(value: Option<&Value>) -> Option<Value> {
    let value = value.filter(|v| is_object(v))?;
    let mut permissions = Map::new();
    for key in ["camera", "microphone", "geolocation", "clipboardWrite"] {
        if get(value, key).is_some_and(is_object) {
            permissions.insert(key.into(), json!({}));
        }
    }
    (!permissions.is_empty()).then_some(Value::Object(permissions))
}

/// v1 boundedName (mcpApp.ts:104-107).
fn bounded_name(value: Option<&Value>) -> Option<&str> {
    as_str(value).filter(|s| !js_trim(s).is_empty() && utf16_len(s) <= MAX_NAME_LENGTH)
}

/// v1 readMcpAppReference (mcpApp.ts:109-135): an MCP App kept for the item; the client still
/// checks that its server and tool are the item's own (v1 mcpAppFromToolItem).
pub fn read_mcp_app_reference(value: Option<&Value>) -> Option<Value> {
    let value = value.filter(|v| is_object(v))?;
    let attachment_id = bounded_name(get(value, "attachmentId"))?;
    let server = bounded_name(get(value, "server"))?;
    let tool = bounded_name(get(value, "tool"))?;
    let resource_uri = as_str(get(value, "resourceUri")).filter(|uri| {
        utf16_len(uri) <= MAX_RESOURCE_URI_LENGTH && uri.starts_with(MCP_APP_RESOURCE_SCHEME)
    })?;
    let mut app = Map::new();
    app.insert("attachmentId".into(), attachment_id.into());
    app.insert("server".into(), server.into());
    app.insert("tool".into(), tool.into());
    app.insert("resourceUri".into(), resource_uri.into());
    if let Some(csp) = read_mcp_app_csp(get(value, "csp")) {
        app.insert("csp".into(), csp);
    }
    if let Some(permissions) = read_mcp_app_permissions(get(value, "permissions")) {
        app.insert("permissions".into(), permissions);
    }
    if let Some(border @ Value::Bool(_)) = get(value, "prefersBorder") {
        app.insert("prefersBorder".into(), border.clone());
    }
    Some(Value::Object(app))
}

/// v1 readToolOutputImage (toolOutput.ts:375-386), as a yes/no: a raster image block the server
/// may serve inline.
fn is_tool_output_image(block: &Value) -> bool {
    if !is_object(block) || as_str(get(block, "type")) != Some("image") {
        return false;
    }
    let source = get(block, "source").filter(|s| is_object(s));
    if let Some(source) = source
        && as_str(get(source, "type")) != Some("base64")
    {
        return false;
    }
    let mime = match source {
        Some(source) => as_str(get(source, "media_type")),
        None => as_str(get(block, "mimeType")),
    };
    mime.is_some_and(|m| IMAGE_MIME_TYPES.contains(&m.to_ascii_lowercase().as_str()))
}

/// v1 outputBlocks + toolOutputImageBlocks (toolOutput.ts:388-407): whether any block is an image.
fn has_image_block(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Array(blocks)) => blocks.iter().any(is_tool_output_image),
        Some(v) => match get(v, "content") {
            Some(Value::Array(blocks)) => blocks.iter().any(is_tool_output_image),
            _ => is_tool_output_image(v),
        },
        None => false,
    }
}

/// v1 mcpToolResultOutput (toolOutput.ts:418-434): the output v1 stored for an MCP result
/// `{content, structuredContent}`: the structured output, with the content beside it only
/// when that carries an image; the content when there is no structured output.
pub fn mcp_tool_result_output(result: &Value) -> Option<Value> {
    let content = get(result, "content");
    let structured = get(result, "structuredContent").filter(|s| match s {
        Value::Object(m) => !m.is_empty(),
        Value::Array(a) => !a.is_empty(),
        _ => true,
    });
    match present(structured) {
        None => present(content).cloned(),
        Some(structured) if has_image_block(content) => Some(json!({
            "content": content.cloned().unwrap_or(Value::Null),
            "structuredContent": structured,
        })),
        Some(structured) => Some(structured.clone()),
    }
}
