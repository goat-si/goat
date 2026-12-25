//! Fail-closed host sanitizer and streaming gate for fenced `genui` / `interactive-card` blocks.
//!
//! Runs the Rust contract validator ([goat2_contracts::validate_genui_card]) at host persistence,
//! live streaming, replay, and remote relay boundaries so invalid or disallowed payloads are
//! neutralized before reaching disk or any client surface (web, desktop, mobile, remote), while
//! valid cards pass through byte-for-byte unchanged.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::fmt;

use goat2_contracts::{
    ContentStreamKind, GenUiCardSpec, InheritedHistory, LogEvent, LogLine, MAX_GENUI_CARD_BYTES,
    TurnItem, TurnItemBody, validate_genui_card,
};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

mod fence_parse;
mod stream_gate;
pub use stream_gate::GenUiStreamGate;

/// Prefix used inside neutralized `text` code blocks when an invalid GenUI card is blocked.
pub const BLOCKED_GENUI_NOTICE_PREFIX: &str = "[invalid genui card blocked: ";

/// Maximum JSON recursion depth accepted when recursively sanitizing tool/wire `serde_json::Value`
/// (aligned with `serde_json`'s default 128 recursion limit).
const MAX_JSON_WALK_DEPTH: usize = 128;

/// Maximum concurrent item gates tracked per remote relay stream.
const MAX_REMOTE_STREAM_GATES: usize = 64;

/// Fast sound pre-check: every CommonMark fenced code block must contain ```` ``` ```` or `~~~`,
/// and every raw HTML `<code>` card bypass must contain `<code` (case-insensitive).
#[inline]
pub fn may_contain_fenced_block(text: &str) -> bool {
    text.contains("```") || text.contains("~~~") || fence_parse::contains_ascii_ci(text, "<code")
}

/// Returns `true` for stream kinds rendered as Markdown (or generic text) that must pass through
/// [GenUiStreamGate] before WS broadcast.
#[inline]
pub fn should_gate_stream_kind(kind: ContentStreamKind) -> bool {
    matches!(
        kind,
        ContentStreamKind::AssistantText
            | ContentStreamKind::ReasoningText
            | ContentStreamKind::ReasoningSummaryText
            | ContentStreamKind::PlanText
            | ContentStreamKind::Unknown
    )
}

/// Parses raw JSON with duplicate-key rejection (preventing cross-parser first-wins/last-wins
/// differentials) and validates it against [goat2_contracts::validate_genui_card].
pub fn parse_and_validate_genui_card(raw: &str) -> Result<(), &'static str> {
    if raw.len() > MAX_GENUI_CARD_BYTES {
        return Err("payload_too_large");
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty");
    }
    let mut value = parse_unique_json_value(trimmed)?;
    let Some(obj) = value.as_object_mut() else {
        return Err("invalid_root");
    };
    // Parity with TS `parseGenUiCard`: top-level `null` for optional collections is treated as empty.
    for key in ["initialState", "bindings", "intents"] {
        if obj.get(key).is_some_and(Value::is_null) {
            obj.remove(key);
        }
    }
    let spec: GenUiCardSpec = serde_json::from_value(value).map_err(|_| "invalid_card_schema")?;
    validate_genui_card(&spec).map_err(|err| err.code)
}

struct UniqueJsonSeed;

impl<'de> DeserializeSeed<'de> for UniqueJsonSeed {
    type Value = Value;

    fn deserialize<D: de::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(UniqueJsonVisitor)
    }
}

struct UniqueJsonVisitor;

impl<'de> Visitor<'de> for UniqueJsonVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a valid JSON value with unique object keys")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(Value::from(v))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(Value::from(v))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
        serde_json::Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom("non-finite number"))
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Value::String(v.to_owned()))
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(Value::String(v))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(Value::Null)
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut out = Vec::new();
        while let Some(elem) = seq.next_element_seed(UniqueJsonSeed)? {
            out.push(elem);
        }
        Ok(Value::Array(out))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut out = Map::new();
        let mut seen = BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !seen.insert(key.clone()) {
                return Err(de::Error::custom("duplicate_key"));
            }
            let val = map.next_value_seed(UniqueJsonSeed)?;
            out.insert(key, val);
        }
        Ok(Value::Object(out))
    }
}

fn parse_unique_json_value(raw: &str) -> Result<Value, &'static str> {
    let mut de = serde_json::Deserializer::from_str(raw);
    let value = match UniqueJsonSeed.deserialize(&mut de) {
        Ok(v) => v,
        Err(err) => {
            if err.to_string().contains("duplicate_key") {
                return Err("duplicate_key");
            }
            return Err("invalid_json");
        }
    };
    de.end().map_err(|_| "invalid_json")?;
    Ok(value)
}

/// Sanitizes every fenced `genui` and `interactive-card` block in `input`.
///
/// Valid top-level blocks pass through byte-for-byte unchanged; invalid, oversized,
/// obfuscated, or container-prefixed blocks are neutralized fail-closed.
pub fn sanitize_markdown_genui_blocks(input: &str) -> Cow<'_, str> {
    if !may_contain_fenced_block(input) {
        return Cow::Borrowed(input);
    }
    let mut gate = GenUiStreamGate::new();
    let mut out = gate.push(input);
    let tail = gate.finish();
    if !tail.is_empty() {
        out.push_str(&tail);
    }
    if out == input {
        Cow::Borrowed(input)
    } else {
        Cow::Owned(out)
    }
}

/// Sanitizes `text` and returns an owned [String].
pub fn sanitize_owned(text: &str) -> String {
    sanitize_markdown_genui_blocks(text).into_owned()
}

/// Sanitizes `text` in place, returning `true` when modified.
pub fn sanitize_string_in_place(text: &mut String) -> bool {
    match sanitize_markdown_genui_blocks(text) {
        Cow::Borrowed(_) => false,
        Cow::Owned(sanitized) => {
            *text = sanitized;
            true
        }
    }
}

/// Recursively sanitizes all string values inside a JSON value (tool outputs, remote frames).
pub fn sanitize_json_value(value: &mut Value) -> bool {
    sanitize_json_value_inner(value, 0)
}

fn sanitize_json_value_inner(value: &mut Value, depth: usize) -> bool {
    if depth > MAX_JSON_WALK_DEPTH {
        return false;
    }
    match value {
        Value::String(s) => sanitize_string_in_place(s),
        Value::Array(items) => {
            let mut changed = false;
            for item in items {
                changed |= sanitize_json_value_inner(item, depth + 1);
            }
            changed
        }
        Value::Object(map) => {
            let mut changed = false;
            for val in map.values_mut() {
                changed |= sanitize_json_value_inner(val, depth + 1);
            }
            changed
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// Sanitizes all markdown-bearing text fields of a [TurnItem] in place.
pub fn sanitize_turn_item(item: &mut TurnItem) -> bool {
    let mut changed = false;
    if let Some(title) = &mut item.title {
        changed |= sanitize_string_in_place(title);
    }
    match &mut item.body {
        TurnItemBody::AssistantMessage { text, .. }
        | TurnItemBody::UserMessage { text, .. }
        | TurnItemBody::Reasoning { text, .. } => {
            changed |= sanitize_string_in_place(text);
        }
        TurnItemBody::ProposedPlan { markdown, .. } => {
            changed |= sanitize_string_in_place(markdown);
        }
        TurnItemBody::CommandExecution { input, output, .. } => {
            changed |= sanitize_string_in_place(input);
            if let Some(out) = output {
                changed |= sanitize_string_in_place(out);
            }
        }
        TurnItemBody::DynamicTool {
            output,
            tool_summary,
            ..
        } => {
            if let Some(val) = output {
                changed |= sanitize_json_value(val);
            }
            if let Some(summary) = tool_summary {
                changed |= sanitize_string_in_place(summary);
            }
        }
        TurnItemBody::Subagent {
            prompt,
            progress,
            result,
            ..
        } => {
            changed |= sanitize_string_in_place(prompt);
            if let Some(p) = progress {
                changed |= sanitize_string_in_place(p);
            }
            if let Some(r) = result {
                changed |= sanitize_string_in_place(r);
            }
        }
        TurnItemBody::SystemNotice { message, .. } => {
            changed |= sanitize_string_in_place(message);
        }
        TurnItemBody::Compaction { summary, .. } | TurnItemBody::Handoff { summary, .. } => {
            if let Some(s) = summary {
                changed |= sanitize_string_in_place(s);
            }
        }
        TurnItemBody::TodoList {
            explanation, steps, ..
        } => {
            if let Some(exp) = explanation {
                changed |= sanitize_string_in_place(exp);
            }
            for step in steps {
                changed |= sanitize_string_in_place(&mut step.text);
            }
        }
        TurnItemBody::ApprovalRequest {
            prompt,
            reason,
            options,
            exact,
            ..
        } => {
            for text in [prompt, reason].into_iter().flatten() {
                if sanitize_string_in_place(text) {
                    // What is left is not what the engine would run.
                    *exact = false;
                    changed = true;
                }
            }
            if let Some(opts) = options {
                for opt in opts {
                    changed |= sanitize_string_in_place(&mut opt.label);
                }
            }
        }
        TurnItemBody::UserInputRequest { questions, .. } => {
            for q in questions {
                changed |= sanitize_string_in_place(&mut q.question);
                changed |= sanitize_string_in_place(&mut q.header);
                for opt in &mut q.options {
                    changed |= sanitize_string_in_place(&mut opt.label);
                    changed |= sanitize_string_in_place(&mut opt.description);
                }
            }
        }
        TurnItemBody::Error { failure, .. } => {
            changed |= sanitize_string_in_place(&mut failure.message);
        }
        TurnItemBody::Unknown(unknown) => {
            for val in unknown.fields.values_mut() {
                changed |= sanitize_json_value(val);
            }
        }
        TurnItemBody::FileChange { .. }
        | TurnItemBody::WebSearch { .. }
        | TurnItemBody::FileSearch { .. }
        | TurnItemBody::Checkpoint { .. }
        | TurnItemBody::ThreadCreated { .. }
        | TurnItemBody::ScreenCell { .. }
        | TurnItemBody::WorkspacePreparation { .. } => {}
    }
    changed
}

/// Sanitizes all markdown-bearing text fields of a [LogEvent] in place.
pub fn sanitize_log_event(event: &mut LogEvent) -> bool {
    let mut changed = false;
    match event {
        LogEvent::ItemCompleted(done) => {
            changed |= sanitize_turn_item(&mut done.item);
        }
        LogEvent::RequestOpened(opened) => {
            changed |= sanitize_string_in_place(&mut opened.summary);
            if let Some(ctx) = &mut opened.context {
                changed |= sanitize_string_in_place(ctx);
            }
            if let Some(item) = &mut opened.item {
                changed |= sanitize_turn_item(item);
            }
            if let Some(opts) = &mut opened.options {
                for opt in opts {
                    changed |= sanitize_string_in_place(&mut opt.label);
                    changed |= sanitize_string_in_place(&mut opt.consequence);
                }
            }
        }
        LogEvent::RequestResolved(resolved) => {
            if let Some(text) = &mut resolved.text {
                changed |= sanitize_string_in_place(text);
            }
        }
        LogEvent::ChildStarted(started) => {
            changed |= sanitize_string_in_place(&mut started.task);
        }
        LogEvent::ChildReported(reported) => {
            changed |= sanitize_string_in_place(&mut reported.summary);
        }
        LogEvent::UserNotified(notified) => {
            changed |= sanitize_string_in_place(&mut notified.text);
        }
        LogEvent::InputAccepted(accepted) => {
            changed |= sanitize_string_in_place(&mut accepted.text);
        }
        LogEvent::InputChanged(ic) => {
            if let Some(text) = &mut ic.text {
                changed |= sanitize_string_in_place(text);
            }
        }
        LogEvent::ThreadChanged(tc) => {
            if let Some(Some(report)) = &mut tc.report {
                changed |= sanitize_string_in_place(&mut report.summary);
            }
        }
        LogEvent::RunFinished(finished) => {
            if let Some(reason) = &mut finished.reason {
                changed |= sanitize_string_in_place(reason);
            }
        }
        LogEvent::GoalUpdated(_)
        | LogEvent::ThreadCreated(_)
        | LogEvent::InputDelivered(_)
        | LogEvent::InputSteering(_)
        | LogEvent::InputSteerRead(_)
        | LogEvent::RunStarted(_)
        | LogEvent::RunAccepted(_)
        | LogEvent::Checkpoint(_)
        | LogEvent::ProviderSwitched(_)
        | LogEvent::SessionCleared(_)
        | LogEvent::GoogleWorkspaceData(_)
        | LogEvent::BotExchangeChanged(_)
        | LogEvent::BranchSwitched(_) => {}
    }
    changed
}

/// Sanitizes a batch of [LogEvent]s in place.
pub fn sanitize_log_events(events: &mut [LogEvent]) -> bool {
    let mut changed = false;
    for event in events {
        changed |= sanitize_log_event(event);
    }
    changed
}

/// Sanitizes one [LogLine] in place.
pub fn sanitize_log_line(line: &mut LogLine) -> bool {
    sanitize_log_event(&mut line.event)
}

/// Sanitizes a slice of [LogLine]s in place.
pub fn sanitize_log_lines(lines: &mut [LogLine]) -> bool {
    let mut changed = false;
    for line in lines {
        changed |= sanitize_log_line(line);
    }
    changed
}

/// Sanitizes all log lines inside an [InheritedHistory] payload in place.
pub fn sanitize_inherited_history(history: &mut InheritedHistory) -> bool {
    let mut changed = false;
    for segment in &mut history.segments {
        changed |= sanitize_log_lines(&mut segment.context_lines);
        changed |= sanitize_log_lines(&mut segment.lines);
    }
    changed
}

/// Sanitizes a relayed JSON wire frame (`thread_event`, `thread_event_batch`, `history_backfill`,
/// `page`, `thread_caught_up`, `item_started`) received from a remote peer host before forwarding to
/// local clients, including `inheritedHistory` on `page` and `thread_caught_up`.
pub fn sanitize_wire_frame_value(frame: &mut Value) -> bool {
    let Some(kind) = frame.get("type").and_then(Value::as_str).map(str::to_owned) else {
        return false;
    };
    match kind.as_str() {
        "thread_event" => frame.get_mut("line").is_some_and(sanitize_json_value),
        "thread_event_batch" | "history_backfill" => {
            frame.get_mut("lines").is_some_and(sanitize_json_value)
        }
        "page" => {
            let mut changed = frame.get_mut("lines").is_some_and(sanitize_json_value);
            changed |= frame
                .get_mut("inheritedHistory")
                .is_some_and(sanitize_json_value);
            changed
        }
        "thread_caught_up" => frame
            .get_mut("inheritedHistory")
            .is_some_and(sanitize_json_value),
        "item_started" => frame.get_mut("item").is_some_and(sanitize_json_value),
        _ => false,
    }
}

#[derive(Debug)]
struct RemoteGateEntry {
    gate: GenUiStreamGate,
    wire_units: u64,
    last_used: u64,
}

/// Per-relay streaming gate for remote `text_append` frames relayed from another host.
///
/// Even when a remote peer runs an older build without host-side GenUI validation, this gate
/// validates/sanitizes streamed `text_append` deltas before forwarding them to local clients.
#[derive(Debug, Default)]
pub struct RemoteTextAppendGate {
    items: HashMap<String, RemoteGateEntry>,
    clock: u64,
}

impl RemoteTextAppendGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Processes a relayed frame value in place. Returns `true` if the frame should be forwarded
    /// to the client, or `false` if this `text_append` delta is currently held pending validation.
    pub fn filter_frame(&mut self, kind: &str, frame: &mut Value) -> bool {
        sanitize_wire_frame_value(frame);
        match kind {
            "thread_reset" => {
                self.items.clear();
                true
            }
            "thread_event" => {
                if let Some(id) = completed_item_id(frame.get("line")) {
                    self.items.remove(id);
                }
                true
            }
            "thread_event_batch" => {
                if let Some(lines) = frame.get("lines").and_then(Value::as_array) {
                    for line in lines {
                        if let Some(id) = completed_item_id(Some(line)) {
                            self.items.remove(id);
                        }
                    }
                }
                true
            }
            "text_append" => self.filter_text_append(frame),
            _ => true,
        }
    }

    fn filter_text_append(&mut self, frame: &mut Value) -> bool {
        let stream_kind = frame.get("streamKind").and_then(Value::as_str);
        if matches!(
            stream_kind,
            Some("command_output" | "file_change_output" | "widget_html")
        ) {
            return true;
        }
        let Some(item_id) = frame
            .get("itemId")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return false;
        };
        let Some(text) = frame.get("text").and_then(Value::as_str).map(str::to_owned) else {
            return false;
        };
        let replace = frame
            .get("replace")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let incoming_offset = frame.get("offset").and_then(Value::as_u64).unwrap_or(0);

        if replace {
            self.items.remove(&item_id);
        }
        if !self.items.contains_key(&item_id) && self.items.len() >= MAX_REMOTE_STREAM_GATES {
            // Evict least-recently-used entry so the incoming item always gets a stateful gate
            // (never fall back to stateless per-chunk sanitization).
            if let Some(oldest_key) = self
                .items
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone())
            {
                self.items.remove(&oldest_key);
            }
        }
        self.clock = self.clock.saturating_add(1);
        let now = self.clock;
        let entry = self
            .items
            .entry(item_id)
            .or_insert_with(|| RemoteGateEntry {
                gate: GenUiStreamGate::new(),
                wire_units: incoming_offset,
                last_used: now,
            });
        entry.last_used = now;
        let emitted = entry.gate.push(&text);
        if emitted.is_empty() && !replace {
            return false;
        }
        let out_offset = entry.wire_units;
        entry.wire_units += emitted.encode_utf16().count() as u64;
        frame["offset"] = Value::from(out_offset);
        frame["text"] = Value::String(emitted);
        true
    }
}

fn completed_item_id(line: Option<&Value>) -> Option<&str> {
    let line = line?;
    if line.get("type").and_then(Value::as_str) != Some("item.completed") {
        return None;
    }
    line.get("item")?.get("id")?.as_str()
}

#[cfg(test)]
mod tests;
