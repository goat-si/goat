//! ACP session updates as GOAT turn items.
//!
//! v1: `packages/provider-acp/src/server/runtimeModel.ts` (tool call state, merge, kind to item type
//! `canonicalItemTypeFromAcpToolKind` :800-818, command extraction), `toolProjection.ts`
//! (exit codes, paths, web search), `assistantSegments.ts` (an assistant segment closes when a tool
//! starts), `unfinishedStop.ts`. GOAT 2 stores finished items only, so a tool is written once it
//! completes or fails, or when the turn ends with it open.
//!
//! Running tool rows (P3-R): v1 `emitTool` (adapter.ts:2474-2843 @916b5ccc1b2) sends a
//! `turn_item.updated` (:2819, :2841) for a tool call first seen pending, in progress or without
//! a status, with status pending or running (`toolStatus`, subagentToolProjection.ts:74-89; the
//! GOAT 2 contract shows both as running), at the ordinal `resolveItemOrdinal`
//! (adapter.ts:1115-1122) fixes at first sight. GOAT 2 sends that row once, live only, as
//! [EngineEvent::ItemStarted] with the item id and ordinal the finished tool keeps, so its
//! [EngineEvent::ItemCompleted] supersedes it in place. v1 resends the running row when its
//! status, title or visible output changes (toolPersistence.ts:7-25); GOAT 2 does not (output
//! streams separately, and the host keeps the one started item until the completion replaces it).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{
    ContentStreamKind, FileChangeDetail, ItemId, MessageId, NativeItemRef, NativeRefStrength,
    NoticeSeverity, PlanId, PlanStep, PlanStepStatus, ThreadId, TurnItem, TurnItemBody,
    TurnItemStatus, WebSearchResult,
};
use goat2_engine_api::EngineEvent;
use goat2_engine_api::tool_media;
use serde_json::{Map, Value, json};

use crate::flavor::{AcpFlavor, BackgroundMutation, BackgroundStatus};
use crate::policy::{ChangedPaths, changed_paths_of_tool_call, merge_changed_paths};
use crate::wire::text_field;

pub(crate) use goat2_engine_api::{normalize_rfc3339, now_ms, parse_rfc3339_ms, rfc3339_ms};

/// v1 `ToolLifecycleItemType` from `canonicalItemTypeFromAcpToolKind` (runtimeModel.ts:800-818).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolItemType {
    DynamicTool,
    CommandExecution,
    FileChange,
    WebSearch,
}

pub fn item_type_for_kind(kind: Option<&str>) -> ToolItemType {
    match kind {
        Some("execute") => ToolItemType::CommandExecution,
        Some("edit" | "delete" | "move") => ToolItemType::FileChange,
        Some("search" | "fetch") => ToolItemType::WebSearch,
        _ => ToolItemType::DynamicTool,
    }
}

/// Merged state of one tool call (v1 `AcpToolCallState` + `mergeToolCallState`).
#[derive(Debug, Clone, Default)]
pub struct ToolState {
    pub tool_call_id: String,
    pub title: Option<String>,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub raw_input: Option<Value>,
    pub raw_output: Option<Value>,
    pub content: Option<Value>,
    pub locations: Option<Value>,
    pub meta: Option<Value>,
    pub name: Option<String>,
    /// Once identified, later partial updates cannot change a screen call into another kind.
    pub is_screen: bool,
    /// Once identified, later partial updates cannot lose Universal Code Mode (`goat_run`) identity.
    pub is_code_run: bool,
    /// Validated single-line cell `title` from `rawInput` (before bounding/redaction).
    pub cell_title: Option<String>,
    pub started_ms: i64,
    /// v1 `AcpToolCallState.changedPaths` (runtimeModel.ts:56-61): every path any update of this
    /// call named, or unknown; None when none did. It only grows (`locations` is what the latest
    /// update says).
    pub changed_paths: Option<ChangedPaths>,
    /// The driver put output into `content` itself (a background completion or hydration, v1
    /// setToolOutputText, toolOutputText.ts:113-131 @916b5ccc1b2), so that text is the final
    /// output even when `rawOutput` holds the start acknowledgement.
    pub output_put: bool,
}

impl ToolState {
    /// Merge one `tool_call` / `tool_call_update` payload. ACP v2 clears a field set to null.
    pub fn merge(&mut self, update: &Value) {
        fn set_str(slot: &mut Option<String>, update: &Value, key: &str) {
            match update.get(key) {
                Some(Value::Null) => *slot = None,
                Some(Value::String(s)) if !s.trim().is_empty() => *slot = Some(s.trim().to_owned()),
                _ => {}
            }
        }
        fn set_value(slot: &mut Option<Value>, update: &Value, key: &str) {
            match update.get(key) {
                Some(Value::Null) => *slot = None,
                Some(value) => *slot = Some(value.clone()),
                None => {}
            }
        }
        set_str(&mut self.title, update, "title");
        set_str(&mut self.kind, update, "kind");
        set_str(&mut self.status, update, "status");
        set_str(&mut self.name, update, "name");
        set_value(&mut self.raw_input, update, "rawInput");
        set_value(&mut self.raw_output, update, "rawOutput");
        set_value(&mut self.content, update, "content");
        set_value(&mut self.locations, update, "locations");
        match update.get("_meta") {
            Some(Value::Null) => self.meta = None,
            Some(Value::Object(incoming)) => {
                let preserved_auto_review = self
                    .meta
                    .as_ref()
                    .and_then(|existing| existing.pointer("/antigravity/autoReview"))
                    .cloned();
                let mut merged = incoming.clone();
                let incoming_sets_auto_review = incoming
                    .get("antigravity")
                    .and_then(Value::as_object)
                    .is_some_and(|agy| agy.contains_key("autoReview"))
                    || incoming.get("antigravity").is_some_and(Value::is_null);
                if let Some(auto_review) = preserved_auto_review
                    && !incoming_sets_auto_review
                {
                    let agy = merged
                        .entry("antigravity".to_owned())
                        .or_insert_with(|| Value::Object(Map::new()));
                    if let Some(agy_map) = agy.as_object_mut() {
                        agy_map.insert("autoReview".into(), auto_review);
                    }
                }
                self.meta = Some(Value::Object(merged));
            }
            Some(value) => self.meta = Some(value.clone()),
            None => {}
        }
        let is_non_mcp_kind = crate::approval_identity::is_non_mcp_tool_kind(self.kind.as_deref());
        let has_goat_server = self
            .raw_input
            .as_ref()
            .and_then(Value::as_object)
            .is_some_and(|o| {
                o.get("server").and_then(Value::as_str) == Some("goat")
                    || o.get("ServerName").and_then(Value::as_str) == Some("goat")
            });
        let has_pure_shell_input = self
            .raw_input
            .as_ref()
            .is_some_and(goat2_contracts::is_pure_shell_command_input);
        let input_for_classify = self.raw_input.as_ref().unwrap_or(&Value::Null);
        let name_is_code_run = self.name.as_deref().is_some_and(|n| {
            (!is_non_mcp_kind
                || has_goat_server
                || crate::approval_identity::is_qualified_goat_tool_name(n))
                && goat2_contracts::is_code_run_tool_call(Some(n), input_for_classify)
        });
        let title_is_code_run = !has_pure_shell_input
            && self.title.as_deref().is_some_and(|t| {
                (!is_non_mcp_kind
                    || has_goat_server
                    || crate::approval_identity::is_qualified_goat_tool_name(t))
                    && goat2_contracts::is_code_run_tool_call(Some(t), input_for_classify)
            });
        let proxy_input_is_code_run = self
            .raw_input
            .as_ref()
            .is_some_and(|input| goat2_contracts::is_code_run_tool_call(None, input));
        self.is_code_run |= name_is_code_run || title_is_code_run || proxy_input_is_code_run;
        // Without input, only a direct canonical screen tool token is conclusive (and bare
        // unqualified titles on non-MCP kinds wait for rawInput so two-step shell updates never
        // latch `is_screen`). With input, structured `name` and MCP proxy fields always classify
        // fail-closed, while genuine pure native shell commands do not inherit screen identity
        // from display `title` text.
        if let Some(input) = self.raw_input.as_ref() {
            let mut screen_candidates: Vec<Option<&str>> = vec![self.name.as_deref(), None];
            if !name_is_code_run
                && let Some(title) = self.title.as_deref()
                && !crate::approval_identity::suppress_title_screen_fallback(
                    self.kind.as_deref(),
                    title,
                    Some(input),
                )
            {
                screen_candidates.push(Some(title));
            }
            self.is_screen |= screen_candidates
                .into_iter()
                .any(|name| goat2_contracts::is_screen_tool_call(name, input));
            if (self.is_screen || self.is_code_run) && self.cell_title.is_none() {
                self.cell_title = goat2_contracts::extract_safe_cell_title(input);
            }
        } else {
            let direct_screen = self
                .name
                .as_deref()
                .is_some_and(goat2_contracts::is_direct_screen_tool_name)
                || (!name_is_code_run
                    && self.title.as_deref().is_some_and(|t| {
                        !crate::approval_identity::suppress_title_screen_fallback(
                            self.kind.as_deref(),
                            t,
                            None,
                        ) && goat2_contracts::is_direct_screen_tool_name(t)
                    }));
            self.is_screen |= direct_screen;
        }
        // Also classify normalized `acp-mcp-call` fallback calls (e.g. `acp-mcp-call screen.run`,
        // `acp-mcp-call code.run`, or nested `surface.call`) so `TurnProjector`, `tool_body`, and
        // `subagents.rs` handle cell calls accurately even without a permission prompt.
        if let Some(call) = crate::mcp_tool::fallback_mcp_call(self) {
            let fallback_code_run =
                goat2_contracts::is_code_run_tool_call(Some(&call.tool_name()), &call.arguments);
            let fallback_screen =
                goat2_contracts::is_screen_tool_call(Some(&call.tool_name()), &call.arguments);
            self.is_code_run |= fallback_code_run;
            self.is_screen |= fallback_screen;
            if (fallback_code_run || fallback_screen) && self.cell_title.is_none() {
                self.cell_title = goat2_contracts::extract_safe_cell_title(&call.arguments);
            }
        }
        // v1 runtimeModel.ts:932,982 (final review finding 2): auto-accept reads all of them.
        self.changed_paths = merge_changed_paths(
            self.changed_paths.take(),
            changed_paths_of_tool_call(update),
        );
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self.status.as_deref(), Some("completed" | "failed"))
    }

    /// The JSON a permission policy reads (v1 request `toolCall`).
    pub fn as_policy_value(&self) -> Value {
        let mut map = Map::new();
        if let Some(kind) = &self.kind {
            map.insert("kind".into(), json!(kind));
        }
        if let Some(v) = &self.raw_input {
            map.insert("rawInput".into(), v.clone());
        }
        if let Some(v) = &self.content {
            map.insert("content".into(), v.clone());
        }
        if let Some(v) = &self.locations {
            map.insert("locations".into(), v.clone());
        }
        Value::Object(map)
    }
}

/// v1 `extractToolCallCommand`: `rawInput.command` (string or argv) or `cmd`.
pub fn tool_command(state: &ToolState) -> Option<String> {
    let input = state.raw_input.as_ref()?;
    for key in ["command", "cmd"] {
        match input.get(key) {
            Some(Value::String(s)) if !s.trim().is_empty() => return Some(s.trim().to_owned()),
            Some(Value::Array(parts)) if !parts.is_empty() => {
                let parts: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
                if !parts.is_empty() {
                    return Some(parts.join(" "));
                }
            }
            _ => {}
        }
    }
    None
}

/// v1 `commandExitCode` (toolProjection.ts:24-33).
pub fn command_exit_code(raw_output: Option<&Value>) -> Option<i32> {
    let record = raw_output?.as_object()?;
    for key in ["exitCode", "exit_code", "code"] {
        if let Some(code) = record.get(key).and_then(Value::as_i64) {
            return i32::try_from(code).ok();
        }
    }
    None
}

/// v1 `resolvedPathInfo` (toolProjection.ts:48-74).
pub fn tool_path(state: &ToolState) -> Option<String> {
    if let Some(Value::Array(locations)) = &state.locations {
        for location in locations {
            if let Some(path) = text_field(location, "path") {
                return Some(path);
            }
        }
    }
    let input = state.raw_input.as_ref()?;
    for key in ["path", "filePath", "file_path", "url", "query", "pattern"] {
        if let Some(path) = text_field(input, key) {
            return Some(path);
        }
    }
    None
}

/// Text of tool output content blocks (v1 `toolCallContentText`).
pub fn tool_output_text(state: &ToolState) -> Option<String> {
    let mut out = String::new();
    if let Some(Value::Array(content)) = &state.content {
        for entry in content {
            if entry.get("type").and_then(Value::as_str) == Some("content")
                && let Some(text) = entry
                    .get("content")
                    .and_then(|c| c.get("text"))
                    .and_then(Value::as_str)
            {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(text);
            }
        }
    }
    if out.is_empty() {
        match &state.raw_output {
            Some(Value::String(s)) => out.push_str(s),
            Some(value) => {
                for key in ["output", "stdout", "formatted_output", "aggregated_output"] {
                    if let Some(text) = value.get(key).and_then(Value::as_str) {
                        out.push_str(text);
                        break;
                    }
                }
            }
            None => {}
        }
    }
    (!out.trim().is_empty()).then_some(out)
}

/// The largest final output of a tool an item carries (owner and lane E 2026-12-01, P2-B): up to
/// it the output passes whole and uncut, a command's and a dynamic (MCP or other non-command)
/// tool's alike, and the store makes the one cut (a command's end, a tool's start; v1
/// CommandOutputHub.ts persistedCommandOutput :85-101 and WireProjection.ts truncateDetail
/// @916b5ccc1b2); over it nothing is kept (`output` None, `outputOmitted: true`), never a cut.
/// Counted after redaction, which reads the whole text: a command's output in UTF-8 bytes, a
/// dynamic tool's value by the bytes of its strings and keys ([value_text_within], the store's
/// definition).
pub use goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES;

/// v1 textFromUnknown (toolOutputText.ts:17-63 @916b5ccc1b2): the text of a `rawOutput` of any
/// shape (string, byte array, list, or the first text-bearing key of a record).
pub(crate) fn text_from_unknown(value: &Value) -> Option<String> {
    fn bytes(value: &Value) -> Option<String> {
        let list = value.as_array().filter(|l| !l.is_empty())?;
        let bytes: Option<Vec<u8>> = list
            .iter()
            .map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok()))
            .collect();
        String::from_utf8(bytes?).ok().filter(|t| !t.is_empty())
    }
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Array(list) => bytes(value).or_else(|| {
            let parts: Vec<String> = list
                .iter()
                .filter_map(text_from_unknown)
                .filter(|t| !t.is_empty())
                .collect();
            (!parts.is_empty()).then(|| parts.join("\n"))
        }),
        Value::Object(record) => {
            for key in [
                "output_for_prompt",
                "stdout",
                "stderr",
                "output",
                "combinedOutput",
                "combined_output",
                "content",
                "text",
                "message",
            ] {
                if let Some(text) = record
                    .get(key)
                    .and_then(text_from_unknown)
                    .filter(|t| !t.is_empty())
                {
                    return Some(text);
                }
            }
            record
                .get("Result")
                .filter(|r| r.is_object())
                .or_else(|| record.get("result").filter(|r| r.is_object()))
                .and_then(text_from_unknown)
        }
        _ => None,
    }
}

/// The final output text of a command or non-MCP tool: v1 persisted `rawOutput ?? content`
/// through textFromUnknown (adapter.ts:2697-2701 @916b5ccc1b2), and kept background output in
/// `rawOutput` (toolOutputText.ts:113-131); GOAT 2 puts that output into `content`
/// ([ToolState::output_put]), so then the content comes first. A `rawOutput` without text (an
/// exit code alone) falls back to the content.
pub fn final_output_text(state: &ToolState) -> Option<String> {
    let raw = || {
        state
            .raw_output
            .as_ref()
            .and_then(text_from_unknown)
            .filter(|t| !t.trim().is_empty())
    };
    if state.output_put {
        tool_output_text(state).or_else(raw)
    } else {
        raw().or_else(|| tool_output_text(state))
    }
}

/// Whether a value's strings and keys hold at most `left` bytes (`left` keeps what is left):
/// the store's count for a dynamic tool's output, restated (goat2-thread-store src/blob.rs
/// `text_within` @f523012c5ed, private to that crate). Numbers, literals and JSON punctuation do
/// not count; a value of exactly `left` bytes fits.
pub fn value_text_within(value: &Value, left: &mut usize) -> bool {
    fn take(left: &mut usize, n: usize) -> bool {
        match left.checked_sub(n) {
            Some(rest) => {
                *left = rest;
                true
            }
            None => false,
        }
    }
    match value {
        Value::String(s) => take(left, s.len()),
        Value::Array(items) => items.iter().all(|item| value_text_within(item, left)),
        Value::Object(map) => map
            .iter()
            .all(|(key, v)| take(left, key.len()) && value_text_within(v, left)),
        _ => true,
    }
}

/// Most line pairs [line_counts] compares after the common start and end are set aside.
const LINE_DIFF_MAX_CELLS: usize = 4_000_000;

/// Lines added and removed by an ordered line diff (a longest common subsequence, as `git diff`
/// counts a whole-file diff), or None when the changed middle is too large to compare. v1 keeps
/// the diff text itself (runtimeModel.ts:385-394); GOAT 2 stores only the counts, so they follow
/// line order (final review finding 16: `a,b` to `b,a` is one line moved, not no change).
fn line_counts(old: &str, new: &str) -> Option<(u32, u32)> {
    let old: Vec<&str> = old.lines().collect();
    let new: Vec<&str> = new.lines().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[prefix..], &new[prefix..]);
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (old, new) = (&old[..old.len() - suffix], &new[..new.len() - suffix]);
    if old.len().saturating_mul(new.len()) > LINE_DIFF_MAX_CELLS {
        return None;
    }
    // One row of the LCS table at a time.
    let mut row = vec![0u32; new.len() + 1];
    for a in old {
        let mut diagonal = 0;
        for (j, b) in new.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if a == b {
                diagonal + 1
            } else {
                above.max(row[j])
            };
            diagonal = above;
        }
    }
    let common = row[new.len()] as usize;
    Some(((new.len() - common) as u32, (old.len() - common) as u32))
}

/// Maximum UTF-8 byte length of a unified `patch` carried inline on a `FileChange` item.
pub const FILE_CHANGE_PATCH_MAX_BYTES: usize = 64 * 1024;

/// The hunks of a diff entry's ACP V2 `patch: {format: "git_patch", text}` when the text is
/// bare unified hunks (starts at an `@@ -` header); anything else is not read as a patch.
fn git_patch_hunks(entry: &Value) -> Option<&str> {
    let patch = entry.get("patch")?;
    if patch.get("format").and_then(Value::as_str) != Some("git_patch") {
        return None;
    }
    patch
        .get("text")
        .and_then(Value::as_str)
        .filter(|text| text.starts_with("@@ -"))
}

/// Lines added and removed by bare unified hunks (no file headers, so a `---` row is a removed
/// line).
fn hunk_line_counts(hunks: &str) -> (u32, u32) {
    let (mut added, mut removed) = (0u32, 0u32);
    for line in hunks.split('\n') {
        match line.as_bytes().first() {
            Some(b'+') => added = added.saturating_add(1),
            Some(b'-') => removed = removed.saturating_add(1),
            _ => {}
        }
    }
    (added, removed)
}

/// Maximum DP table size for computing an ordered LCS edit script in unified diff hunks.
/// Larger changed middles fall back to a single replacement hunk so huge files never stall CPU.
const UNIFIED_DIFF_LCS_MAX_CELLS: usize = 1_000_000;

/// Number of unchanged context lines kept around each change in unified diff hunks.
const UNIFIED_DIFF_CONTEXT_LINES: usize = 3;

fn quote_diff_path(path: &str) -> String {
    let mut quoted = String::with_capacity(path.len());
    let mut needs = false;
    for c in path.chars() {
        let code = c as u32;
        let escaped = match c {
            '"' | '\\' => format!("\\{c}"),
            '\t' => "\\t".into(),
            '\n' => "\\n".into(),
            '\r' => "\\r".into(),
            _ if code < 0x20 || code == 0x7f => format!("\\{code:03o}"),
            _ => c.to_string(),
        };
        needs |= escaped.len() != c.len_utf8() || !escaped.starts_with(c);
        quoted.push_str(&escaped);
    }
    if needs {
        format!("\"{quoted}\"")
    } else {
        path.to_owned()
    }
}

fn diff_header_path(prefix: &str, path: &str) -> String {
    let normalized = path.trim_start_matches('/');
    let normalized = if normalized.is_empty() {
        "file"
    } else {
        normalized
    };
    quote_diff_path(&format!("{prefix}{normalized}"))
}

/// Split `text` into `(line, has_trailing_newline)` pairs, preserving whether the final line
/// ended with `\n`.
fn split_diff_lines(text: &str) -> Vec<(&str, bool)> {
    if text.is_empty() {
        return Vec::new();
    }
    let trailing_nl = text.ends_with('\n');
    let body = text.strip_suffix('\n').unwrap_or(text);
    let mut lines: Vec<(&str, bool)> = body.split('\n').map(|line| (line, true)).collect();
    if !trailing_nl && let Some(last) = lines.last_mut() {
        last.1 = false;
    }
    lines
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffOp<'a> {
    Equal(&'a str, bool),
    Delete(&'a str, bool),
    Insert(&'a str, bool),
}

/// Build unified diff hunks (`@@ -<old> +<new> @@\n...`) between `old` and `new`, applying a
/// 1-based `old_start_offset` / `new_start_offset` for snippet edits (`1, 1` for full-file diffs).
pub(crate) fn build_unified_hunks(
    old: &str,
    new: &str,
    old_start_offset: usize,
    new_start_offset: usize,
) -> Option<String> {
    if old == new {
        return None;
    }
    let old_lines = split_diff_lines(old);
    let new_lines = split_diff_lines(new);
    let prefix = old_lines
        .iter()
        .zip(&new_lines)
        .take_while(|(a, b)| a == b)
        .count();
    let rem_old = &old_lines[prefix..];
    let rem_new = &new_lines[prefix..];
    let suffix = rem_old
        .iter()
        .rev()
        .zip(rem_new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mid_old = &rem_old[..rem_old.len() - suffix];
    let mid_new = &rem_new[..rem_new.len() - suffix];
    if mid_old.is_empty() && mid_new.is_empty() {
        return None;
    }

    let mut ops: Vec<DiffOp<'_>> =
        Vec::with_capacity(old_lines.len().saturating_add(new_lines.len()));
    for &(line, has_nl) in &old_lines[..prefix] {
        ops.push(DiffOp::Equal(line, has_nl));
    }

    if mid_old.len().saturating_mul(mid_new.len()) <= UNIFIED_DIFF_LCS_MAX_CELLS {
        let m = mid_old.len();
        let n = mid_new.len();
        let cols = n + 1;
        let mut dp = vec![0u32; (m + 1) * cols];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                dp[i * cols + j] = if mid_old[i] == mid_new[j] {
                    dp[(i + 1) * cols + (j + 1)] + 1
                } else {
                    dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0usize, 0usize);
        while i < m && j < n {
            if mid_old[i] == mid_new[j] {
                ops.push(DiffOp::Equal(mid_old[i].0, mid_old[i].1));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
                ops.push(DiffOp::Delete(mid_old[i].0, mid_old[i].1));
                i += 1;
            } else {
                ops.push(DiffOp::Insert(mid_new[j].0, mid_new[j].1));
                j += 1;
            }
        }
        while i < m {
            ops.push(DiffOp::Delete(mid_old[i].0, mid_old[i].1));
            i += 1;
        }
        while j < n {
            ops.push(DiffOp::Insert(mid_new[j].0, mid_new[j].1));
            j += 1;
        }
    } else {
        for &(line, has_nl) in mid_old {
            ops.push(DiffOp::Delete(line, has_nl));
        }
        for &(line, has_nl) in mid_new {
            ops.push(DiffOp::Insert(line, has_nl));
        }
    }

    for &(line, has_nl) in &old_lines[old_lines.len() - suffix..] {
        ops.push(DiffOp::Equal(line, has_nl));
    }

    let mut old_pos = Vec::with_capacity(ops.len() + 1);
    let mut new_pos = Vec::with_capacity(ops.len() + 1);
    let (mut oi, mut ni) = (0usize, 0usize);
    for op in &ops {
        old_pos.push(oi);
        new_pos.push(ni);
        match op {
            DiffOp::Equal(_, _) => {
                oi += 1;
                ni += 1;
            }
            DiffOp::Delete(_, _) => oi += 1,
            DiffOp::Insert(_, _) => ni += 1,
        }
    }
    old_pos.push(oi);
    new_pos.push(ni);

    let mut hunk_ranges: Vec<(usize, usize)> = Vec::new();
    let mut k = 0usize;
    while k < ops.len() {
        if matches!(ops[k], DiffOp::Equal(_, _)) {
            k += 1;
            continue;
        }
        let change_start = k;
        while k < ops.len() && !matches!(ops[k], DiffOp::Equal(_, _)) {
            k += 1;
        }
        let change_end = k;
        let hunk_start = change_start.saturating_sub(UNIFIED_DIFF_CONTEXT_LINES);
        let hunk_end = (change_end + UNIFIED_DIFF_CONTEXT_LINES).min(ops.len());
        if let Some(last) = hunk_ranges.last_mut()
            && hunk_start <= last.1
        {
            last.1 = hunk_end;
        } else {
            hunk_ranges.push((hunk_start, hunk_end));
        }
    }
    if hunk_ranges.is_empty() {
        return None;
    }

    let old_base = old_start_offset.max(1);
    let new_base = new_start_offset.max(1);
    let mut out_lines: Vec<String> = Vec::new();
    for (hunk_start, hunk_end) in hunk_ranges {
        let old_count = old_pos[hunk_end] - old_pos[hunk_start];
        let new_count = new_pos[hunk_end] - new_pos[hunk_start];
        let old_start = if old_count == 0 {
            old_pos[hunk_start] + old_base - 1
        } else {
            old_pos[hunk_start] + old_base
        };
        let new_start = if new_count == 0 {
            new_pos[hunk_start] + new_base - 1
        } else {
            new_pos[hunk_start] + new_base
        };
        out_lines.push(format!(
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@"
        ));
        for &op in &ops[hunk_start..hunk_end] {
            match op {
                DiffOp::Equal(line, has_nl) => {
                    out_lines.push(format!(" {line}"));
                    if !has_nl {
                        out_lines.push("\\ No newline at end of file".to_owned());
                    }
                }
                DiffOp::Delete(line, has_nl) => {
                    out_lines.push(format!("-{line}"));
                    if !has_nl {
                        out_lines.push("\\ No newline at end of file".to_owned());
                    }
                }
                DiffOp::Insert(line, has_nl) => {
                    out_lines.push(format!("+{line}"));
                    if !has_nl {
                        out_lines.push("\\ No newline at end of file".to_owned());
                    }
                }
            }
        }
    }
    Some(out_lines.join("\n"))
}

/// Redacts a unified diff patch through `redaction` (session needles first, then shared
/// `goat2-secret-redaction` text rules). Strips the 1-byte `+`/`-`/` ` diff prefix on body lines
/// first so rules whose boundary excludes `-` (such as `sk-...` and `eyJ...`) still match secrets
/// at column 0 of deleted lines, then runs a whole-patch pass for multi-line patterns.
fn scrub_unified_patch(redaction: &crate::tool_redaction::ToolRedaction, patch: &str) -> String {
    let mut lines = Vec::new();
    for line in patch.split('\n') {
        let is_header = line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("diff --git ")
            || line.starts_with("@@ ");
        if !is_header
            && let Some(first) = line.as_bytes().first().copied()
            && matches!(first, b'+' | b'-' | b' ')
        {
            let scrubbed = redaction.scrub_output_text(&line[1..]);
            let mut rebuilt = String::with_capacity(1 + scrubbed.len());
            rebuilt.push(first as char);
            rebuilt.push_str(&scrubbed);
            lines.push(rebuilt);
        } else {
            lines.push(redaction.scrub_output_text(line));
        }
    }
    redaction.scrub_output_text(&lines.join("\n"))
}

/// Build a single git-style unified diff section (`diff --git a/<p> b/<p>\n...`).
fn build_unified_diff_section(
    path: &str,
    operation: &str,
    old: Option<&str>,
    new: &str,
    start_line_offset: usize,
) -> Option<String> {
    let a_path = diff_header_path("a/", path);
    let b_path = diff_header_path("b/", path);
    if operation == "add" || old.is_none() {
        let new_lines = split_diff_lines(new);
        let mut lines = vec![
            format!("diff --git {a_path} {b_path}"),
            "new file mode 100644".to_owned(),
            "--- /dev/null".to_owned(),
            format!("+++ {b_path}"),
        ];
        if !new_lines.is_empty() {
            lines.push(format!("@@ -0,0 +1,{} @@", new_lines.len()));
            for (line, has_nl) in new_lines {
                lines.push(format!("+{line}"));
                if !has_nl {
                    lines.push("\\ No newline at end of file".to_owned());
                }
            }
        }
        return Some(lines.join("\n"));
    }
    let old_text = old.unwrap_or("");
    if operation == "delete" && new.is_empty() {
        let old_lines = split_diff_lines(old_text);
        let mut lines = vec![
            format!("diff --git {a_path} {b_path}"),
            "deleted file mode 100644".to_owned(),
            format!("--- {a_path}"),
            "+++ /dev/null".to_owned(),
        ];
        if !old_lines.is_empty() {
            lines.push(format!("@@ -1,{} +0,0 @@", old_lines.len()));
            for (line, has_nl) in old_lines {
                lines.push(format!("-{line}"));
                if !has_nl {
                    lines.push("\\ No newline at end of file".to_owned());
                }
            }
        }
        return Some(lines.join("\n"));
    }
    let hunks = build_unified_hunks(old_text, new, start_line_offset, start_line_offset)?;
    Some(format!(
        "diff --git {a_path} {b_path}\n--- {a_path}\n+++ {b_path}\n{hunks}"
    ))
}

/// v1 #4041 `AntigravityEditLocation.ts` CANONICAL_ALIAS_ORDER, then the other agents' names:
/// the first present (non-null) string wins, so PascalCase beats its short and snake aliases.
const EDIT_OLD_KEYS: &[&str] = &[
    "TargetContent",
    "Target",
    "target_content",
    "target",
    "old_string",
    "oldString",
    "old_text",
    "oldText",
];
const EDIT_NEW_KEYS: &[&str] = &[
    "ReplacementContent",
    "Replacement",
    "replacement_content",
    "replacement",
    "new_string",
    "newString",
    "new_text",
    "newText",
];

fn raw_input_str<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
    let map = input.as_object()?;
    for key in keys {
        if let Some(s) = map.get(*key).and_then(Value::as_str) {
            return Some(s);
        }
    }
    None
}

fn raw_input_start_line(value: &Value) -> usize {
    ["StartLine", "start_line", "startLine"]
        .iter()
        .find_map(|key| value.get(*key).and_then(Value::as_u64))
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n >= 1)
        .unwrap_or(1)
}

/// The finished body for a tool call. It carries the tool's final output as reported (owner
/// 2026-12-01: the store keeps it in a blob); [TurnProjector] redacts it and keeps it whole or omits it
/// ([TOOL_OUTPUT_READ_MAX_BYTES]) before it leaves the driver.
pub fn tool_body(state: &ToolState) -> TurnItemBody {
    if state.is_screen {
        let existing_meta = if state.is_terminal() {
            state
                .raw_output
                .as_ref()
                .or(state.content.as_ref())
                .map(crate::mcp_tool::mcp_output)
                .and_then(|out| goat2_contracts::tool_output::compact_tool_output(Some(&out)))
                .and_then(|m| m.screen_run)
                .and_then(|sr| goat2_contracts::sanitize_screen_run_meta(&sr))
        } else {
            None
        };
        let safe_title = state
            .cell_title
            .as_deref()
            .and_then(|t| goat2_contracts::validate_safe_cell_title_str(Some(t)))
            .or_else(|| existing_meta.as_ref().and_then(|m| m.title.clone()));
        let merged_meta = match (existing_meta, safe_title) {
            (Some(mut meta), title) => {
                if title.is_some() {
                    meta.title = title;
                }
                goat2_contracts::sanitize_screen_run_meta(&meta)
            }
            (None, Some(title)) => Some(goat2_contracts::ScreenRunMeta {
                title: Some(title),
                ..Default::default()
            }),
            (None, None) => None,
        };
        let tool_summary = merged_meta
            .as_ref()
            .and_then(goat2_contracts::format_screen_run_summary);
        let output_meta = merged_meta.map(|sr| {
            Box::new(goat2_contracts::CompactToolOutput {
                screen_run: Some(sr),
                ..Default::default()
            })
        });
        return TurnItemBody::DynamicTool {
            tool_name: Some("goat_screen_run".into()),
            input: Value::Null,
            output: None,
            output_omitted: None,
            tool_summary,
            output_meta,
        };
    }
    let has_output = tool_output_text(state).is_some() || state.raw_output.is_some();
    if state.is_code_run {
        let output = state
            .raw_output
            .as_ref()
            .or(state.content.as_ref())
            .map(crate::mcp_tool::mcp_output)
            .filter(|v| !v.is_null());
        let output_meta = if state.is_terminal() {
            goat2_contracts::tool_output::compact_tool_output(output.as_ref())
        } else {
            None
        };
        let fallback_args = crate::mcp_tool::fallback_mcp_call(state).map(|c| c.arguments);
        let raw_input_source = fallback_args
            .as_ref()
            .or(state.raw_input.as_ref())
            .unwrap_or(&Value::Null);
        let mut sanitized_input = goat2_contracts::sanitize_code_run_input(raw_input_source);
        if let Some(title) = state
            .cell_title
            .as_deref()
            .and_then(|t| goat2_contracts::validate_safe_cell_title_str(Some(t)))
            && let Some(obj) = sanitized_input.as_object_mut()
            && !obj.contains_key("title")
        {
            obj.insert("title".into(), Value::String(title));
        }
        let safe_title = sanitized_input.get("title").and_then(Value::as_str);
        let tool_summary = output_meta.as_deref().and_then(|meta| {
            let calls = meta.inner_calls.as_deref()?;
            let total = meta
                .inner_calls_total
                .as_ref()
                .and_then(|n| n.as_u64())
                .and_then(|n| u32::try_from(n).ok());
            goat2_contracts::format_code_run_summary(calls, total, safe_title)
        });
        return TurnItemBody::DynamicTool {
            tool_name: Some("goat_run".into()),
            input: sanitized_input,
            output_omitted: (output.is_none() && has_output).then_some(true),
            output,
            tool_summary,
            output_meta,
        };
    }
    // An MCP call is an MCP row whatever its ACP kind (Antigravity's call_mcp_tool is an execute
    // call; v1 adapter.ts:2756 checks the MCP identity before the kind). It keeps only its
    // goat_call target and, once finished, the compact metadata of its output (crate::mcp_tool).
    if let Some(call) = crate::mcp_tool::mcp_call(state) {
        let output = state
            .raw_output
            .as_ref()
            .or(state.content.as_ref())
            .map(crate::mcp_tool::mcp_output)
            .filter(|v| !v.is_null());
        return TurnItemBody::DynamicTool {
            tool_name: Some(call.tool_name()),
            input: crate::mcp_tool::goat_call_target(&call),
            output_omitted: (output.is_none() && has_output).then_some(true),
            output,
            tool_summary: None,
            output_meta: crate::mcp_tool::output_meta(state),
        };
    }
    match item_type_for_kind(state.kind.as_deref()) {
        ToolItemType::CommandExecution => {
            let output = final_output_text(state);
            TurnItemBody::CommandExecution {
                input: tool_command(state)
                    .or_else(|| state.title.clone())
                    .unwrap_or_else(|| "command".to_owned()),
                command_actions: None,
                output_omitted: (output.is_none() && has_output).then_some(true),
                output,
                output_indicates_failure: (state.status.as_deref() == Some("failed"))
                    .then_some(true),
                exit_code: if state.is_terminal() {
                    command_exit_code(state.raw_output.as_ref())
                } else {
                    None
                },
            }
        }
        ToolItemType::FileChange => {
            let mut additions = 0;
            let mut deletions = 0;
            let mut counted = true;
            let mut changes = Vec::new();
            let mut sections: Vec<String> = Vec::new();
            let mut has_content_diff = false;
            if let Some(Value::Array(content)) = &state.content {
                for entry in content {
                    if entry.get("type").and_then(Value::as_str) != Some("diff") {
                        continue;
                    }
                    has_content_diff = true;
                    // Compact hunks (ACP V2 `patch: {format: "git_patch"}`; Antigravity's
                    // oversized-diff compaction, v1 #4040) stand for the whole file's diff.
                    if let Some(hunks) = git_patch_hunks(entry) {
                        let path = text_field(entry, "path").unwrap_or_default();
                        let (a, d) = hunk_line_counts(hunks);
                        additions += a;
                        deletions += d;
                        let section_path = if path.is_empty() {
                            tool_path(state).unwrap_or_else(|| "file".to_owned())
                        } else {
                            path.clone()
                        };
                        let a_path = diff_header_path("a/", &section_path);
                        let b_path = diff_header_path("b/", &section_path);
                        sections.push(format!(
                            "diff --git {a_path} {b_path}\n--- {a_path}\n+++ {b_path}\n{hunks}"
                        ));
                        if !path.is_empty() {
                            changes.push(FileChangeDetail {
                                operation: "modify".to_owned(),
                                path,
                                old_path: None,
                                file_type: None,
                                mime_type: None,
                            });
                        }
                        continue;
                    }
                    let path = text_field(entry, "path").unwrap_or_default();
                    let old = entry.get("oldText").and_then(Value::as_str);
                    let new = entry.get("newText").and_then(Value::as_str).unwrap_or("");
                    match line_counts(old.unwrap_or(""), new) {
                        Some((a, d)) => {
                            additions += a;
                            deletions += d;
                        }
                        None => counted = false,
                    }
                    let operation = match (state.kind.as_deref(), old) {
                        (Some("delete"), _) => "delete",
                        (Some("move"), _) => "move",
                        (_, None) => "add",
                        _ => "modify",
                    };
                    let section_path = if path.is_empty() {
                        tool_path(state).unwrap_or_else(|| "file".to_owned())
                    } else {
                        path.clone()
                    };
                    if let Some(section) =
                        build_unified_diff_section(&section_path, operation, old, new, 1)
                    {
                        sections.push(section);
                    }
                    if !path.is_empty() {
                        changes.push(FileChangeDetail {
                            operation: operation.to_owned(),
                            path,
                            old_path: None,
                            file_type: None,
                            mime_type: None,
                        });
                    }
                }
            }
            if !has_content_diff && let Some(input) = state.raw_input.as_ref() {
                let raw_path = [
                    "Path",
                    "path",
                    "TargetFile",
                    "file_path",
                    "filePath",
                    "filename",
                ]
                .iter()
                .find_map(|key| text_field(input, key))
                .or_else(|| tool_path(state));
                let display_path = raw_path.as_deref().unwrap_or("file");

                if let Some(chunks) = input
                    .get("ReplacementChunks")
                    .or_else(|| input.get("replacement_chunks"))
                    .and_then(Value::as_array)
                    && !chunks.is_empty()
                {
                    let mut parsed_chunks: Vec<(usize, &str, &str)> = Vec::new();
                    for chunk in chunks {
                        let old = raw_input_str(chunk, EDIT_OLD_KEYS);
                        let new = raw_input_str(chunk, EDIT_NEW_KEYS);
                        if old.is_none() && new.is_none() {
                            continue;
                        }
                        let old_text = old.unwrap_or("");
                        let new_text = new.unwrap_or("");
                        if old_text == new_text {
                            continue;
                        }
                        parsed_chunks.push((raw_input_start_line(chunk), old_text, new_text));
                    }
                    // Sort chunks by old-file start line (stable for equal/missing lines) and
                    // accumulate the running line delta so subsequent hunks number their new side
                    // accurately.
                    parsed_chunks.sort_by_key(|(start, _, _)| *start);
                    let mut file_hunks = Vec::new();
                    let mut line_delta: isize = 0;
                    for (old_start, old_text, new_text) in parsed_chunks {
                        match line_counts(old_text, new_text) {
                            Some((a, d)) => {
                                additions += a;
                                deletions += d;
                            }
                            None => counted = false,
                        }
                        let new_start =
                            usize::try_from((old_start as isize).saturating_add(line_delta))
                                .unwrap_or(1)
                                .max(1);
                        if let Some(hunks) =
                            build_unified_hunks(old_text, new_text, old_start, new_start)
                        {
                            file_hunks.push(hunks);
                        }
                        let old_len = split_diff_lines(old_text).len() as isize;
                        let new_len = split_diff_lines(new_text).len() as isize;
                        line_delta = line_delta.saturating_add(new_len - old_len);
                    }
                    if !file_hunks.is_empty() {
                        let a_path = diff_header_path("a/", display_path);
                        let b_path = diff_header_path("b/", display_path);
                        sections.push(format!(
                            "diff --git {a_path} {b_path}\n--- {a_path}\n+++ {b_path}\n{}",
                            file_hunks.join("\n")
                        ));
                        if let Some(path) = raw_path {
                            changes.push(FileChangeDetail {
                                operation: "modify".to_owned(),
                                path,
                                old_path: None,
                                file_type: None,
                                mime_type: None,
                            });
                        }
                    }
                } else {
                    let old = raw_input_str(input, EDIT_OLD_KEYS);
                    let new = raw_input_str(input, EDIT_NEW_KEYS);
                    if old.is_some() || new.is_some() {
                        let old_text = old.unwrap_or("");
                        let new_text = new.unwrap_or("");
                        if old_text != new_text {
                            match line_counts(old_text, new_text) {
                                Some((a, d)) => {
                                    additions += a;
                                    deletions += d;
                                }
                                None => counted = false,
                            }
                            let operation = match state.kind.as_deref() {
                                Some("delete") if new_text.is_empty() => "delete",
                                Some("move") => "move",
                                _ => "modify",
                            };
                            if let Some(section) = build_unified_diff_section(
                                display_path,
                                operation,
                                Some(old_text),
                                new_text,
                                raw_input_start_line(input),
                            ) {
                                sections.push(section);
                            }
                            if let Some(path) = raw_path {
                                changes.push(FileChangeDetail {
                                    operation: operation.to_owned(),
                                    path,
                                    old_path: None,
                                    file_type: None,
                                    mime_type: None,
                                });
                            }
                        }
                    } else if let Some(content) = raw_input_str(
                        input,
                        &["Content", "CodeContent", "content", "new_content", "text"],
                    ) {
                        match line_counts("", content) {
                            Some((a, d)) => {
                                additions += a;
                                deletions += d;
                            }
                            None => counted = false,
                        }
                        if let Some(section) =
                            build_unified_diff_section(display_path, "add", None, content, 1)
                        {
                            sections.push(section);
                        }
                        if let Some(path) = raw_path {
                            changes.push(FileChangeDetail {
                                operation: "add".to_owned(),
                                path,
                                old_path: None,
                                file_type: None,
                                mime_type: None,
                            });
                        }
                    }
                }
            }
            let (patch, patch_omitted) = if sections.is_empty() {
                (None, None)
            } else {
                let raw_patch = sections.join("\n");
                // Fast-path cap here; `TurnProjector::scrubbed_body` runs session exact needles
                // before the shared credential ruleset and re-checks `FILE_CHANGE_PATCH_MAX_BYTES`.
                if raw_patch.len() <= FILE_CHANGE_PATCH_MAX_BYTES * 2 {
                    (Some(raw_patch), None)
                } else {
                    (None, Some(true))
                }
            };
            TurnItemBody::FileChange {
                file_name: tool_path(state)
                    .or_else(|| changes.first().map(|c| c.path.clone()))
                    .or_else(|| state.title.clone())
                    .unwrap_or_else(|| "file".to_owned()),
                additions: (counted && !changes.is_empty()).then_some(additions),
                deletions: (counted && !changes.is_empty()).then_some(deletions),
                diff_str: None,
                patch,
                patch_omitted,
                changes: (!changes.is_empty()).then_some(changes),
            }
        }
        ToolItemType::WebSearch => {
            let input = state.raw_input.clone().unwrap_or(Value::Null);
            let query = ["query", "search_query", "q", "url", "pattern"]
                .iter()
                .find_map(|key| text_field(&input, key))
                .or_else(|| state.title.clone());
            let mut results = Vec::new();
            if let Some(text) = tool_output_text(state) {
                for word in text.split_whitespace() {
                    if (word.starts_with("http://") || word.starts_with("https://"))
                        && results.len() < 20
                    {
                        let url = word.trim_end_matches(['.', ',', ';', ':', ')', ']']);
                        if !results
                            .iter()
                            .any(|r: &WebSearchResult| r.url.as_deref() == Some(url))
                        {
                            results.push(WebSearchResult {
                                title: None,
                                url: Some(url.to_owned()),
                                snippet: None,
                            });
                        }
                    }
                }
            }
            TurnItemBody::WebSearch {
                patterns: query.map(|q| vec![q]),
                results: (!results.is_empty()).then_some(results),
            }
        }
        ToolItemType::DynamicTool => {
            // The text when there is one, else the raw value v1 stored (adapter.ts:1722-1766).
            let output = final_output_text(state)
                .map(Value::String)
                .or_else(|| state.raw_output.clone().filter(|v| !v.is_null()));
            TurnItemBody::DynamicTool {
                tool_name: state.name.clone().or_else(|| state.title.clone()),
                input: state.raw_input.clone().unwrap_or_else(|| json!({})),
                output_omitted: (output.is_none() && has_output).then_some(true),
                output,
                tool_summary: None,
                output_meta: None,
            }
        }
    }
}

/// Most image blocks one tool row's output holds (the host's `MAX_TOOL_OUTPUT_IMAGES_PER_ITEM`).
#[cfg(test)]
const MAX_TOOL_ROW_IMAGES: usize = tool_media::MAX_IMAGES;

/// The finished row's output with images after its text (goat2-engine-api
/// `tool_media::append_tool_images`, the shapes the host's tool image intake and clients read).
fn append_tool_images(body: &mut TurnItemBody, images: Vec<Value>) {
    tool_media::append_tool_images(body, images);
}

/// Image blocks a finished tool's result holds inline that its row would drop (lane ENG-MEDIA):
/// an ACP image content block (`{"type": "content", "content": {"type": "image", ...}}`; GOAT 1
/// showed it as `[ACP image (...)]` text, runtimeModel.ts:358-361) and an MCP image block in
/// `rawOutput` (a block list or an MCP result's `content`), as the Codex block, each image once,
/// at most [tool_media::MAX_IMAGES] and the row's base64 for [tool_media::MAX_TOTAL_BYTES].
pub fn inline_result_images(state: &ToolState) -> Vec<Value> {
    let max_chars = (tool_media::MAX_TOTAL_BYTES as usize).div_ceil(3) * 4;
    let mut images: Vec<Value> = Vec::new();
    let mut chars = 0usize;
    let mut push = |block: Option<Value>| {
        let Some(block) = block else { return };
        let len = block["data"].as_str().map_or(0, str::len);
        if images.len() >= tool_media::MAX_IMAGES
            || chars.saturating_add(len) > max_chars
            || images.iter().any(|kept| kept["data"] == block["data"])
        {
            return;
        }
        chars += len;
        images.push(block);
    };
    if let Some(Value::Array(content)) = &state.content {
        for entry in content {
            if entry.get("type").and_then(Value::as_str) == Some("content") {
                push(
                    entry
                        .get("content")
                        .and_then(tool_media::inline_image_block),
                );
            }
        }
    }
    let raw_blocks = match &state.raw_output {
        Some(Value::Array(blocks)) => Some(blocks),
        Some(Value::Object(map)) => map.get("content").and_then(Value::as_array),
        _ => None,
    };
    for block in raw_blocks.into_iter().flatten() {
        push(tool_media::inline_image_block(block));
    }
    images
}

/// The image a finished `read` row names in the thread's workspace (lane ENG-MEDIA): agents such
/// as Copilot answer a read of an image with text only (`Viewed image file successfully.`) and
/// name the file in `locations` or `rawInput`. Read with goat2-engine-api
/// `tool_media::image_block_below` (only below the workspace, `written` or its `canonical` form
/// pinned when the session started, link-free, one link, at most 10 MiB, sniffed), as GOAT 1
/// showed a workspace image a read row named (`viewedImagePath`,
/// packages/provider-acp/src/server/subagentTranscript.ts:183-198).
pub fn workspace_read_image(state: &ToolState, written: &Path, canonical: &Path) -> Option<Value> {
    if state.kind.as_deref() != Some("read") || state.status.as_deref() != Some("completed") {
        return None;
    }
    let mut paths: Vec<String> = Vec::new();
    if let Some(Value::Array(locations)) = &state.locations {
        paths.extend(
            locations
                .iter()
                .take(4)
                .filter_map(|location| text_field(location, "path")),
        );
    }
    if let Some(input) = &state.raw_input {
        for key in [
            "path",
            "file_path",
            "filePath",
            "absolute_path",
            "absolutePath",
        ] {
            if let Some(path) = text_field(input, key) {
                paths.push(path);
            }
        }
    }
    let mut tried: Vec<&str> = Vec::new();
    for path in &paths {
        if tried.contains(&path.as_str()) {
            continue;
        }
        tried.push(path);
        if let Some((block, _)) =
            tool_media::image_block_below(written, canonical, path, tool_media::MAX_IMAGE_BYTES)
        {
            return Some(block);
        }
    }
    None
}

/// The body of a tool shown running: [tool_body] without the output it reported so far (output
/// text blocks and `rawOutput`), so the started item carries no output (EngineEvent::ItemStarted).
/// Diffs stay: for an edit they are the change itself, as v1's running row shows it.
pub fn started_tool_body(state: &ToolState) -> TurnItemBody {
    let mut state = state.clone();
    state.raw_output = None;
    if let Some(Value::Array(content)) = &mut state.content {
        content.retain(|entry| entry.get("type").and_then(Value::as_str) != Some("content"));
    }
    let mut body = tool_body(&state);
    // Content left after that (diffs, terminal references) is no output of a running row.
    match &mut body {
        TurnItemBody::CommandExecution {
            output,
            output_omitted,
            ..
        } => {
            *output = None;
            *output_omitted = None;
        }
        TurnItemBody::DynamicTool {
            output,
            output_omitted,
            ..
        } => {
            *output = None;
            *output_omitted = None;
        }
        _ => {}
    }
    body
}

fn tool_status(state: &ToolState, turn_end: Option<TurnItemStatus>) -> TurnItemStatus {
    match state.status.as_deref() {
        Some("completed") => TurnItemStatus::Completed,
        Some("failed") => TurnItemStatus::Failed,
        _ => turn_end.unwrap_or(TurnItemStatus::Running),
    }
}

/// v1 `update.messageId` of a text chunk (adapter.ts:3966, :3979); empty counts as none
/// (v1 `messageId || null`, adapter.ts:1520). Full `agent_message` / `agent_thought` updates
/// keep appending to the open segment as before.
fn chunk_message_id(update: &Value) -> Option<String> {
    match update.get("sessionUpdate").and_then(Value::as_str) {
        Some("agent_message_chunk" | "agent_thought_chunk") => update
            .get("messageId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
        _ => None,
    }
}

#[derive(Debug)]
struct Segment {
    item_id: ItemId,
    text: String,
    started_ms: i64,
    /// The agent's `messageId` (v1 `sourceMessageId`): a tool does not close a named segment.
    message_id: Option<String>,
    /// Taken at the first visible text (v1 `resolveItemOrdinal` at the first emission,
    /// adapter.ts:1115-1122, :1304), so a segment that continues across a tool stays above it.
    ordinal: Option<u32>,
    /// The markdown state at the end of [Self::text] (owner decision G19).
    scan: MarkdownScan,
    /// Bytes appended since a tool found this segment (without a `messageId`) inside an
    /// unfinished markdown construct and kept it open; None while it is not held.
    held: Option<usize>,
}

/// Most text a held segment takes after the tool that would have closed it (owner decision G19).
const HOLD_MAX_BYTES: usize = 2048;

/// Owner decision G19, a deliberate step beyond v1: whether streamed markdown ends inside a
/// construct that a tool call must not cut. Conservative by design: an unclosed `[` or `](`
/// link, open inline code (a backtick run waiting for a run of the same length), an open code
/// fence (a line starting with three or more backticks), or a URL token (`scheme://` with no
/// whitespace after it). A blank line ends links and inline code, as markdown paragraphs do.
#[derive(Debug, Clone, Default)]
struct MarkdownScan {
    in_fence: bool,
    /// Length of the backtick run that opened inline code.
    inline: Option<usize>,
    /// Backticks seen in a row, not yet resolved.
    run: usize,
    run_at_line_start: bool,
    brackets: usize,
    /// The last character closed a `[...]` (a `(` next opens a link destination).
    after_bracket: bool,
    /// Inside a link destination, with its nested parenthesis depth.
    dest: Option<usize>,
    url: bool,
    escaped: bool,
    /// Some(n) while the current line holds only n spaces.
    line_indent: Option<usize>,
    line_blank: bool,
    tail: [char; 3],
    /// The last character closed a construct.
    closed: bool,
    last_ws: bool,
}

impl MarkdownScan {
    fn new() -> Self {
        Self {
            line_indent: Some(0),
            line_blank: true,
            ..Self::default()
        }
    }

    fn feed(&mut self, text: &str) {
        for c in text.chars() {
            self.push(c);
        }
    }

    fn remember(&mut self, c: char) {
        self.tail = [self.tail[1], self.tail[2], c];
    }

    /// Resolve a pending backtick run; true when it closed a fence or inline code.
    fn resolve_run(&mut self) -> bool {
        let n = std::mem::take(&mut self.run);
        if n == 0 {
            return false;
        }
        if self.run_at_line_start && n >= 3 && self.inline.is_none() {
            self.in_fence = !self.in_fence;
            if self.in_fence {
                self.brackets = 0;
                self.dest = None;
                self.url = false;
            }
            return !self.in_fence;
        }
        if self.in_fence {
            return false;
        }
        match self.inline {
            Some(open) if open == n => {
                self.inline = None;
                true
            }
            Some(_) => false,
            None => {
                self.inline = Some(n);
                false
            }
        }
    }

    fn push(&mut self, c: char) {
        let in_code = self.in_fence || self.inline.is_some();
        // An escaped backtick outside code is literal.
        if c == '`' && (in_code || !self.escaped) {
            if self.run == 0 {
                self.run_at_line_start = self.line_indent.is_some_and(|n| n <= 3);
            }
            self.run += 1;
            self.line_indent = None;
            self.line_blank = false;
            self.closed = false;
            self.last_ws = false;
            self.after_bracket = false;
            self.remember(c);
            return;
        }
        self.resolve_run();
        self.closed = false;
        let ws = c.is_whitespace();
        self.last_ws = ws;
        if c == '\n' {
            if self.line_blank && !self.in_fence {
                self.brackets = 0;
                self.inline = None;
            }
            self.dest = None;
            self.url = false;
            self.escaped = false;
            self.after_bracket = false;
            self.line_indent = Some(0);
            self.line_blank = true;
            self.remember(c);
            return;
        }
        self.line_indent = match self.line_indent {
            Some(n) if c == ' ' => Some(n + 1),
            _ => None,
        };
        if !ws {
            self.line_blank = false;
        }
        let after_bracket = std::mem::take(&mut self.after_bracket);
        if self.in_fence || self.inline.is_some() {
            self.escaped = false;
        } else if std::mem::take(&mut self.escaped) {
            // An escaped character is literal.
        } else if c == '\\' {
            self.escaped = true;
        } else if ws {
            self.url = false;
        } else if let Some(depth) = self.dest {
            match c {
                '(' => self.dest = Some(depth + 1),
                ')' if depth == 0 => {
                    self.dest = None;
                    self.closed = true;
                }
                ')' => self.dest = Some(depth - 1),
                _ => {}
            }
        } else if !self.url {
            match c {
                '(' if after_bracket => self.dest = Some(0),
                '[' => self.brackets += 1,
                ']' if self.brackets > 0 => {
                    self.brackets -= 1;
                    self.after_bracket = true;
                }
                '/' if self.tail[1] == ':'
                    && self.tail[2] == '/'
                    && self.tail[0].is_ascii_alphanumeric() =>
                {
                    self.url = true;
                }
                _ => {}
            }
        }
        self.remember(c);
    }

    /// The state with a trailing backtick run resolved.
    fn settled(&self) -> Self {
        let mut state = self.clone();
        if state.run > 0 {
            state.closed = state.resolve_run();
        }
        state
    }

    /// The text ends inside a link, inline code, a code fence or a URL token.
    fn unfinished(&self) -> bool {
        let s = self.settled();
        s.in_fence || s.inline.is_some() || s.brackets > 0 || s.dest.is_some() || s.url
    }

    /// The text ends at whitespace or at the character that closed a construct.
    fn at_boundary(&self) -> bool {
        let s = self.settled();
        s.last_ws || s.closed
    }
}

/// The flavor hooks the projector calls.
#[derive(Clone)]
struct Hooks(Arc<dyn AcpFlavor>);

impl std::fmt::Debug for Hooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.driver())
    }
}

fn running_status(status: Option<&str>) -> bool {
    !matches!(status, Some("completed" | "failed"))
}

/// v1 `setToolOutputText` / `appendToolContentText` (toolOutputText.ts) on GOAT 2's tool state.
fn put_tool_output(tool: &mut ToolState, text: &str, append: bool) {
    let mut content = match (&tool.content, append) {
        (Some(Value::Array(list)), true) => list.clone(),
        _ => Vec::new(),
    };
    let extended = content.last_mut().is_some_and(|last| {
        if last.get("type").and_then(Value::as_str) != Some("content") {
            return false;
        }
        match last.get_mut("content") {
            Some(inner) if inner.get("type").and_then(Value::as_str) == Some("text") => {
                let previous = inner
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                inner["text"] = json!(format!("{previous}{text}"));
                true
            }
            _ => false,
        }
    });
    if !extended {
        content.push(json!({"type": "content", "content": {"type": "text", "text": text}}));
    }
    tool.content = Some(Value::Array(content));
    tool.output_put = true;
}

/// Turns one prompt's session updates into engine events.
#[derive(Debug)]
pub struct TurnProjector {
    pub thread_id: ThreadId,
    pub driver: String,
    pub session_id: String,
    pub turn_id: String,
    ordinal: u32,
    counter: u32,
    assistant: Option<Segment>,
    reasoning: Option<Segment>,
    tools: Vec<ToolState>,
    written_tools: Vec<String>,
    plan: Option<(PlanId, Vec<PlanStep>)>,
    /// Text of every finished assistant segment (the turn's answer, for diagnostics and tests).
    pub answer: String,
    /// Monotonic counter incremented whenever non-whitespace assistant text is appended in this
    /// turn, used to tell whether the agent produced an actual reply after a refused/declined tool
    /// permission.
    assistant_text_seq: u64,
    hooks: Option<Hooks>,
    launch_env: Vec<(String, String)>,
    /// v1 `toolCallIdsByBackgroundTaskId`.
    background_tasks: Vec<(String, String)>,
    /// v1 `persistentBackgroundTaskIds`.
    persistent_tasks: HashSet<String>,
    /// v1 `endedBackgroundTaskIds`: tasks a structured end closed.
    ended_tasks: HashSet<String>,
    /// v1 `awaitingBackgroundHydration`.
    awaiting_hydration: HashSet<String>,
    /// v1 `lastCapturedProposedPlan` for this turn: (item id, plan id, ordinal, markdown).
    proposed: Option<(ItemId, PlanId, u32, String)>,
    /// Paths content chunks named for calls this turn has no update of (v1 `trackChunkPaths`).
    chunk_paths: HashMap<String, ChangedPaths>,
    /// More calls than that map holds had such chunks: every call's paths are unknown.
    chunk_paths_overflow: bool,
    /// Ordinals of tools shown running ([EngineEvent::ItemStarted]), kept for their completion
    /// (v1 `context.itemOrdinals` / `resolveItemOrdinal`, adapter.ts:1115-1122).
    tool_ordinals: HashMap<String, u32>,
    /// The session's GOAT MCP token and private home, kept out of MCP rows.
    redaction: Arc<crate::tool_redaction::ToolRedaction>,
    /// The thread's workspace (the session's `cwd`) as written and its canonical form pinned when
    /// the session started: the only folder a read row's image is read from
    /// ([workspace_read_image]).
    workspace: Option<(PathBuf, PathBuf)>,
    /// [TOOL_OUTPUT_READ_MAX_BYTES]; tests set a smaller one to keep their memory small.
    output_read_max_bytes: usize,
}

impl TurnProjector {
    pub fn new(
        thread_id: ThreadId,
        driver: impl Into<String>,
        session_id: impl Into<String>,
        turn_id: impl Into<String>,
        first_ordinal: u32,
    ) -> Self {
        Self {
            thread_id,
            driver: driver.into(),
            session_id: session_id.into(),
            turn_id: turn_id.into(),
            ordinal: first_ordinal,
            counter: 0,
            assistant: None,
            reasoning: None,
            tools: Vec::new(),
            written_tools: Vec::new(),
            plan: None,
            answer: String::new(),
            assistant_text_seq: 0,
            hooks: None,
            launch_env: Vec::new(),
            background_tasks: Vec::new(),
            persistent_tasks: HashSet::new(),
            ended_tasks: HashSet::new(),
            awaiting_hydration: HashSet::new(),
            proposed: None,
            chunk_paths: HashMap::new(),
            chunk_paths_overflow: false,
            tool_ordinals: HashMap::new(),
            redaction: Arc::default(),
            workspace: None,
            output_read_max_bytes: TOOL_OUTPUT_READ_MAX_BYTES,
        }
    }

    /// The output bound under test (memory: the real bound is 64 MiB).
    #[cfg(test)]
    pub(crate) fn with_output_read_max_bytes(mut self, bound: usize) -> Self {
        self.output_read_max_bytes = bound;
        self
    }

    /// The secrets MCP rows must not show (the credential ruleset applies without them too).
    pub fn with_redaction(mut self, redaction: Arc<crate::tool_redaction::ToolRedaction>) -> Self {
        self.redaction = redaction;
        self
    }

    /// The thread's workspace as written and its canonical form pinned at session start, whose
    /// images a finished read row may show ([workspace_read_image]). No canonical form, no reads.
    pub fn with_workspace(
        mut self,
        written: impl Into<PathBuf>,
        canonical: Option<PathBuf>,
    ) -> Self {
        let written = written.into();
        self.workspace = canonical
            .filter(|c| c.is_absolute() && written.is_absolute())
            .map(|c| (written, c));
        self
    }

    /// A tool's body with an MCP row's kept parts and any tool's output through
    /// [crate::tool_redaction] (the whole text), then kept whole up to the projector's output bound
    /// ([TOOL_OUTPUT_READ_MAX_BYTES]) or, over it, omitted (`outputOmitted: true`), never cut.
    fn scrubbed_body(&self, state: &ToolState, body: TurnItemBody) -> TurnItemBody {
        let mut body = body;
        if matches!(body, TurnItemBody::DynamicTool { .. })
            && (state.is_screen || state.is_code_run || crate::mcp_tool::mcp_call(state).is_some())
        {
            self.redaction.scrub_mcp_body(&mut body);
        }
        let bound = self.output_read_max_bytes;
        match &mut body {
            TurnItemBody::CommandExecution {
                output,
                output_omitted,
                ..
            } => {
                if let Some(text) = output.take() {
                    let text = self.redaction.scrub_output_text(&text);
                    if text.len() <= bound {
                        *output = Some(text);
                    } else {
                        *output_omitted = Some(true);
                    }
                }
            }
            TurnItemBody::DynamicTool {
                output,
                output_omitted,
                ..
            } => {
                if let Some(mut value) = output.take() {
                    self.redaction.scrub_output_value(&mut value);
                    let mut left = bound;
                    if value_text_within(&value, &mut left) {
                        *output = Some(value);
                    } else {
                        *output_omitted = Some(true);
                    }
                }
            }
            TurnItemBody::FileChange {
                patch,
                patch_omitted,
                ..
            } => {
                if let Some(text) = patch.take() {
                    if text.contains("[Earlier output truncated]") {
                        // Source text was front-truncated before diff synthesis (e.g. Antigravity
                        // bound_text); fail closed rather than emit broken line numbers or a
                        // partial credential tail.
                        *patch_omitted = Some(true);
                    } else {
                        let text = scrub_unified_patch(&self.redaction, &text);
                        if text.len() <= FILE_CHANGE_PATCH_MAX_BYTES {
                            *patch = Some(text);
                        } else {
                            *patch_omitted = Some(true);
                        }
                    }
                }
            }
            _ => {}
        }
        body
    }

    /// Let the flavor normalize tool calls and report background tasks and plan files.
    /// `launch_env` is the session's launch environment (plan file paths read it).
    pub fn with_flavor(
        mut self,
        flavor: Arc<dyn AcpFlavor>,
        launch_env: Vec<(String, String)>,
    ) -> Self {
        self.hooks = Some(Hooks(flavor));
        self.launch_env = launch_env;
        self
    }

    pub fn next_ordinal(&self) -> u32 {
        self.ordinal
    }

    /// Reserve the next ordinal for an item the driver builds itself (subagents).
    pub fn take_ordinal(&mut self) -> u32 {
        let ordinal = self.ordinal;
        self.ordinal += 1;
        ordinal
    }

    fn new_item_id(&mut self, kind: &str) -> ItemId {
        self.counter += 1;
        ItemId::new(format!("{}:{kind}:{}", self.turn_id, self.counter))
    }

    fn item(
        &mut self,
        id: ItemId,
        native_id: Option<String>,
        status: TurnItemStatus,
        title: Option<String>,
        started_ms: Option<i64>,
        body: TurnItemBody,
    ) -> TurnItem {
        let ordinal = self.ordinal;
        self.ordinal += 1;
        self.item_at(ordinal, id, native_id, status, title, started_ms, body)
    }

    /// [Self::item] at an ordinal taken before (a tool shown running keeps its place).
    #[allow(clippy::too_many_arguments)]
    fn item_at(
        &self,
        ordinal: u32,
        id: ItemId,
        native_id: Option<String>,
        status: TurnItemStatus,
        title: Option<String>,
        started_ms: Option<i64>,
        body: TurnItemBody,
    ) -> TurnItem {
        let now = now_ms();
        TurnItem {
            id,
            thread_id: self.thread_id.clone(),
            run_id: None,
            provider_thread_id: Some(self.session_id.clone()),
            provider_turn_id: Some(self.turn_id.clone()),
            native_item_ref: Some(NativeItemRef {
                driver: self.driver.clone(),
                native_id,
                strength: NativeRefStrength::Weak,
                fingerprint: None,
                ordinal: None,
            }),
            parent_item_id: None,
            ordinal,
            status,
            title,
            started_at: started_ms.map(rfc3339_ms),
            completed_at: Some(rfc3339_ms(now)),
            updated_at: rfc3339_ms(now),
            body,
        }
    }

    fn completed(&self, item: TurnItem) -> EngineEvent {
        EngineEvent::ItemCompleted {
            turn_id: self.turn_id.clone(),
            item: Box::new(item),
            locator: None,
        }
    }

    fn close_assistant(&mut self, out: &mut Vec<EngineEvent>) {
        if let Some(segment) = self.assistant.take() {
            if segment.text.trim().is_empty() {
                return;
            }
            if !self.answer.is_empty() {
                self.answer.push('\n');
            }
            self.answer.push_str(&segment.text);
            let message_id = MessageId::new(segment.item_id.as_str());
            let ordinal = segment.ordinal.unwrap_or_else(|| self.take_ordinal());
            let item = self.item_at(
                ordinal,
                segment.item_id,
                None,
                TurnItemStatus::Completed,
                None,
                Some(segment.started_ms),
                TurnItemBody::AssistantMessage {
                    phase: None,
                    delivery: None,
                    message_id,
                    text: segment.text,
                    attachments: None,
                    streaming: false,
                },
            );
            out.push(self.completed(item));
        }
    }

    fn close_reasoning(&mut self, out: &mut Vec<EngineEvent>) {
        if let Some(segment) = self.reasoning.take() {
            if segment.text.trim().is_empty() {
                return;
            }
            let ordinal = segment.ordinal.unwrap_or_else(|| self.take_ordinal());
            let item = self.item_at(
                ordinal,
                segment.item_id,
                None,
                TurnItemStatus::Completed,
                None,
                Some(segment.started_ms),
                TurnItemBody::Reasoning {
                    text: segment.text,
                    streaming: false,
                },
            );
            out.push(self.completed(item));
        }
    }

    /// Close streaming segments (a tool, request or notice comes next).
    pub fn close_segments(&mut self, out: &mut Vec<EngineEvent>) {
        self.close_reasoning(out);
        self.close_assistant(out);
    }

    /// v1 emitTool (adapter.ts:2480-2483): a tool closes only a segment without a `messageId`.
    /// Owner decision G19 (a deliberate v1 delta): such a segment that ends inside an unfinished
    /// markdown construct ([MarkdownScan]) is held open instead, so the text after the tool can
    /// finish it; it keeps its place above the tool row. A `tool_call_update` takes the same
    /// rule as a `tool_call` (v1 runs emitTool for both): a held segment is still unfinished, so
    /// an update of the tool it spans does not close it; a finished one closes as in v1.
    fn close_unnamed_segments(&mut self, out: &mut Vec<EngineEvent>) {
        for reasoning in [true, false] {
            let segment = if reasoning {
                self.reasoning.as_mut()
            } else {
                self.assistant.as_mut()
            };
            let Some(segment) = segment.filter(|s| s.message_id.is_none()) else {
                continue;
            };
            if segment.scan.unfinished() {
                segment.held.get_or_insert(0);
            } else if reasoning {
                self.close_reasoning(out);
            } else {
                self.close_assistant(out);
            }
        }
    }

    /// v1 appendText (adapter.ts:1509-1537) for the assistant or reasoning segment: another
    /// `messageId` closes the open one, an open segment without one takes the first later id.
    /// Returns the segment's item id, and whether a held segment (owner decision G19) is now
    /// to close: its construct finished at a whitespace or construct boundary, or it took
    /// [HOLD_MAX_BYTES] since the tool. Text deltas are appended whole.
    fn append_segment(
        &mut self,
        reasoning: bool,
        text: &str,
        message_id: Option<String>,
        out: &mut Vec<EngineEvent>,
    ) -> (ItemId, bool) {
        let current = if reasoning {
            &self.reasoning
        } else {
            &self.assistant
        };
        let switches = current.as_ref().is_some_and(
            |s| matches!((&s.message_id, &message_id), (Some(open), Some(new)) if open != new),
        );
        if switches {
            if reasoning {
                self.close_reasoning(out);
            } else {
                self.close_assistant(out);
            }
        }
        let opens = if reasoning {
            self.reasoning.is_none()
        } else {
            self.assistant.is_none()
        };
        if opens {
            let item_id = self.new_item_id(if reasoning { "reasoning" } else { "assistant" });
            let segment = Some(Segment {
                item_id,
                text: String::new(),
                started_ms: now_ms(),
                message_id: None,
                ordinal: None,
                scan: MarkdownScan::new(),
                held: None,
            });
            if reasoning {
                self.reasoning = segment;
            } else {
                self.assistant = segment;
            }
        }
        let needs_ordinal = {
            let segment = if reasoning {
                &self.reasoning
            } else {
                &self.assistant
            };
            let segment = segment.as_ref().expect("segment");
            segment.ordinal.is_none() && !(segment.text.trim().is_empty() && text.trim().is_empty())
        };
        let ordinal = needs_ordinal.then(|| self.take_ordinal());
        let segment = if reasoning {
            self.reasoning.as_mut()
        } else {
            self.assistant.as_mut()
        }
        .expect("segment");
        if segment.message_id.is_none() {
            segment.message_id = message_id;
        }
        if segment.message_id.is_some() {
            // A named segment continues across tools as in v1; it is no longer held.
            segment.held = None;
        }
        if ordinal.is_some() {
            segment.ordinal = ordinal;
        }
        segment.text.push_str(text);
        segment.scan.feed(text);
        let release = segment.held.as_mut().is_some_and(|held| {
            *held += text.len();
            *held >= HOLD_MAX_BYTES || (!segment.scan.unfinished() && segment.scan.at_boundary())
        });
        let item_id = segment.item_id.clone();
        if !reasoning && !text.trim().is_empty() {
            self.assistant_text_seq += 1;
        }
        (item_id, release)
    }

    /// Monotonic sequence of non-empty assistant text chunks observed in this turn.
    pub fn assistant_text_seq(&self) -> u64 {
        self.assistant_text_seq
    }

    pub fn tool(&self, tool_call_id: &str) -> Option<&ToolState> {
        self.tools.iter().find(|t| t.tool_call_id == tool_call_id)
    }

    /// True while any root-session tool call in this turn (other than `ignored` tool call ids,
    /// such as an in-progress native `schedule` timer) has not reached a terminal status.
    pub fn has_running_tools_except(&self, ignored: &HashSet<String>) -> bool {
        self.tools
            .iter()
            .any(|tool| !tool.is_terminal() && !ignored.contains(&tool.tool_call_id))
    }

    /// True when an open assistant segment currently ends inside an unfinished markdown construct
    /// (code fence, inline code, link, or URL), indicating streaming is mid-construct.
    pub fn has_unfinished_markdown(&self) -> bool {
        self.assistant
            .as_ref()
            .is_some_and(|segment| segment.scan.unfinished())
    }

    /// True while a reasoning segment is currently open (the model is still thinking).
    pub fn has_open_reasoning(&self) -> bool {
        self.reasoning.is_some()
    }

    /// What auto-accept knows of a call from this turn's updates: its kind and every path they
    /// named (v1 `autoAcceptPolicyRequest`'s tracked tool, autoAcceptEdits.ts:148-160).
    pub fn tracked_call(&self, tool_call_id: &str) -> (Option<String>, Option<ChangedPaths>) {
        let tool = self.tool(tool_call_id);
        let kind = tool.and_then(|t| t.kind.clone());
        let mut paths = tool.and_then(|t| t.changed_paths.clone());
        if self.chunk_paths_overflow {
            paths = Some(ChangedPaths::Unknown);
        } else if let Some(extra) = self.chunk_paths.get(tool_call_id) {
            paths = merge_changed_paths(paths, extra.clone());
        }
        (kind, paths)
    }

    pub fn tool_item_id(&self, tool_call_id: &str) -> ItemId {
        ItemId::new(format!("{}:tool:{tool_call_id}", self.turn_id))
    }

    fn tool_title(&self, state: &ToolState, body: &TurnItemBody) -> Option<String> {
        if state.is_screen {
            let from_meta = match body {
                TurnItemBody::DynamicTool { output_meta, .. } => output_meta
                    .as_deref()
                    .and_then(|m| m.screen_run.as_ref())
                    .and_then(|sr| sr.title.as_deref()),
                _ => None,
            };
            self.redaction
                .scrub_safe_cell_title(state.cell_title.as_deref())
                .or_else(|| self.redaction.scrub_safe_cell_title(from_meta))
                .or_else(|| Some("Screen tool".into()))
        } else if state.is_code_run {
            self.redaction
                .scrub_safe_cell_title(state.cell_title.as_deref())
                .or_else(|| Some("Code mode".into()))
        } else {
            state.title.clone()
        }
    }

    fn write_tool(
        &mut self,
        index: usize,
        turn_end: Option<TurnItemStatus>,
        out: &mut Vec<EngineEvent>,
    ) {
        let state = self.tools[index].clone();
        if self.written_tools.contains(&state.tool_call_id) {
            return;
        }
        self.written_tools.push(state.tool_call_id.clone());
        let id = self.tool_item_id(&state.tool_call_id);
        let status = tool_status(&state, turn_end);
        let native_id = Some(state.tool_call_id.clone());
        let mut body = self.scrubbed_body(&state, tool_body(&state));
        // Images join the output after redaction, so the credential rules never rewrite image
        // bytes (the host stores them as thread blobs): the ones the flavor read from its own
        // folder, else the ones the result holds inline but the row dropped, else the workspace
        // image a read row names. A row already showing an image is left as it is, and screen and
        // code-run rows keep their own output rules (screen output is never kept).
        if state.is_terminal()
            && !state.is_screen
            && !state.is_code_run
            && let TurnItemBody::DynamicTool {
                output,
                output_omitted: None | Some(false),
                ..
            } = &body
            && !output.as_ref().is_some_and(tool_media::has_inline_images)
        {
            let mut images = match &self.hooks {
                Some(hooks) => hooks.0.tool_result_images(&self.session_id, &state),
                None => Vec::new(),
            };
            if images.is_empty() {
                images = inline_result_images(&state);
            }
            if images.is_empty()
                && let Some((written, canonical)) = &self.workspace
                && let Some(image) = workspace_read_image(&state, written, canonical)
            {
                images.push(image);
            }
            append_tool_images(&mut body, images);
        }
        let title = self.tool_title(&state, &body);
        // A tool shown running keeps the ordinal it took then (v1 resolveItemOrdinal).
        let item = match self.tool_ordinals.remove(&state.tool_call_id) {
            Some(ordinal) => self.item_at(
                ordinal,
                id,
                native_id,
                status,
                title,
                Some(state.started_ms),
                body,
            ),
            None => self.item(id, native_id, status, title, Some(state.started_ms), body),
        };
        out.push(self.completed(item));
    }

    /// Show a tool that is still running (v1 emitTool's running `turn_item.updated`,
    /// adapter.ts:2648-2843): once per call, never for a call already completed or failed
    /// (written), with the id, kind and title its completion uses and without output.
    fn start_tool(&mut self, index: usize, out: &mut Vec<EngineEvent>) {
        let state = &self.tools[index];
        if state.is_terminal()
            || self.written_tools.contains(&state.tool_call_id)
            || self.tool_ordinals.contains_key(&state.tool_call_id)
        {
            return;
        }
        let state = state.clone();
        let ordinal = self.take_ordinal();
        self.tool_ordinals
            .insert(state.tool_call_id.clone(), ordinal);
        let body = self.scrubbed_body(&state, started_tool_body(&state));
        let title = self.tool_title(&state, &body);
        let mut item = self.item_at(
            ordinal,
            self.tool_item_id(&state.tool_call_id),
            Some(state.tool_call_id.clone()),
            TurnItemStatus::Running,
            title,
            Some(state.started_ms),
            body,
        );
        item.completed_at = None;
        out.push(EngineEvent::ItemStarted {
            turn_id: self.turn_id.clone(),
            item: Box::new(item),
        });
    }

    /// Track a tool call seen outside `session/update` (a permission request's `toolCall`).
    /// It is not shown running here: v1 `beginApprovalRequest` (adapter.ts:4148-4215) projects the
    /// request, not the tool; the call's next `tool_call` / `tool_call_update` shows it.
    pub fn observe_tool_call(&mut self, tool_call: &Value) -> Option<ToolState> {
        let id = text_field(tool_call, "toolCallId")?;
        let index = match self.tools.iter().position(|t| t.tool_call_id == id) {
            Some(index) => index,
            None => {
                self.tools.push(ToolState {
                    tool_call_id: id,
                    started_ms: now_ms(),
                    ..ToolState::default()
                });
                self.tools.len() - 1
            }
        };
        self.tools[index].merge(tool_call);
        // v1 emitTool (adapter.ts:2485-2487) keeps the normalized state.
        if let Some(hooks) = &self.hooks {
            let merged = std::mem::take(&mut self.tools[index]);
            self.tools[index] = hooks.0.normalize_tool_call(merged);
        }
        Some(self.tools[index].clone())
    }

    /// Apply one normalized `update` object.
    pub fn apply(&mut self, update: &Value, out: &mut Vec<EngineEvent>) {
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "agent_message_chunk" | "agent_message" => {
                let Some(text) = content_text(update.get("content")) else {
                    return;
                };
                self.close_reasoning(out);
                let (item_id, release) =
                    self.append_segment(false, &text, chunk_message_id(update), out);
                out.push(EngineEvent::TextDelta {
                    turn_id: self.turn_id.clone(),
                    item_id,
                    text,
                });
                if release {
                    self.close_assistant(out);
                }
            }
            "agent_thought_chunk" | "agent_thought" => {
                let Some(text) = content_text(update.get("content")) else {
                    return;
                };
                self.close_assistant(out);
                let (item_id, release) =
                    self.append_segment(true, &text, chunk_message_id(update), out);
                // Reasoning streams as reasoning (live UI, side chat), never as assistant text.
                out.push(EngineEvent::ContentDelta {
                    turn_id: self.turn_id.clone(),
                    item_id,
                    stream_kind: ContentStreamKind::ReasoningText,
                    text,
                });
                if release {
                    self.close_reasoning(out);
                }
            }
            "tool_call" | "tool_call_update" => {
                self.close_unnamed_segments(out);
                if self.observe_tool_call(update).is_none() {
                    return;
                }
                let id = text_field(update, "toolCallId").unwrap_or_default();
                self.after_tool_update(&id, out);
            }
            // v1 `trackChunkPaths` (autoAcceptEdits.ts:177-182, adapter.ts:4016-4023): a content
            // chunk that names files counts for auto-accept (GOAT 2 does not show chunk output).
            "tool_call_content_chunk" => {
                let (Some(id), Some(content)) =
                    (text_field(update, "toolCallId"), update.get("content"))
                else {
                    return;
                };
                let paths = changed_paths_of_tool_call(&json!({ "content": [content] }));
                if let Some(tool) = self.tools.iter_mut().find(|t| t.tool_call_id == id) {
                    tool.changed_paths = merge_changed_paths(tool.changed_paths.take(), paths);
                } else if let Some(merged) =
                    merge_changed_paths(self.chunk_paths.remove(&id), paths)
                {
                    if self.chunk_paths.len() >= crate::policy::MAX_UNREAD_TOOL_CALLS {
                        self.chunk_paths_overflow = true;
                        self.chunk_paths.clear();
                    } else {
                        self.chunk_paths.insert(id, merged);
                    }
                }
            }
            // v1 adapter.ts:4047-4087: background output Grok injects as user text (subagent end
            // notices in the same text are the tracker's).
            "user_message_chunk" => {
                let content = update.get("content");
                if content.and_then(|c| c.get("type")).and_then(Value::as_str) != Some("text") {
                    return;
                }
                if let Some(text) = content.and_then(|c| c.get("text")).and_then(Value::as_str) {
                    self.injected_user_text(text);
                }
            }
            "plan" => {
                let steps = plan_steps(update);
                let plan_id = self
                    .plan
                    .as_ref()
                    .map(|(id, _)| id.clone())
                    .unwrap_or_else(|| PlanId::new(format!("{}:plan", self.turn_id)));
                self.plan = Some((plan_id, steps));
            }
            // v1 acpNoticeContent (noticeProjection.ts:14-24): title, then the description after a
            // blank line; severities other than info keep the warning treatment.
            "notice" => {
                let Some(title) = text_field(update, "title") else {
                    return;
                };
                self.close_segments(out);
                let message = match text_field(update, "description") {
                    Some(description) => format!("{title}\n\n{description}"),
                    None => title,
                };
                let severity = match update.get("severity").and_then(Value::as_str) {
                    Some("info") => Some(NoticeSeverity::Info),
                    _ => Some(NoticeSeverity::Warning),
                };
                let id = self.new_item_id("notice");
                let item = self.item(
                    id,
                    None,
                    TurnItemStatus::Completed,
                    None,
                    None,
                    TurnItemBody::SystemNotice { message, severity },
                );
                out.push(self.completed(item));
            }
            _ => {}
        }
    }

    /// Emit a system notice (unfinished stop reasons, auth hints).
    pub fn notice(&mut self, message: String, warning: bool, out: &mut Vec<EngineEvent>) {
        self.close_segments(out);
        let id = self.new_item_id("notice");
        let item = self.item(
            id,
            None,
            TurnItemStatus::Completed,
            None,
            None,
            TurnItemBody::SystemNotice {
                message,
                severity: Some(if warning {
                    NoticeSeverity::Warning
                } else {
                    NoticeSeverity::Info
                }),
            },
        );
        out.push(self.completed(item));
    }

    /// Record a proposed plan (v1 `captureProposedPlan`).
    pub fn proposed_plan(&mut self, markdown: String, out: &mut Vec<EngineEvent>) {
        // v1 adapter.ts:1157-1192: trimmed, empty skipped, the same plan twice in a turn skipped; a
        // changed plan updates the turn's one proposed-plan item.
        let markdown = markdown.trim().to_owned();
        if markdown.is_empty() {
            return;
        }
        if self
            .proposed
            .as_ref()
            .is_some_and(|(_, _, _, last)| *last == markdown)
        {
            return;
        }
        self.close_segments(out);
        let (id, plan_id, ordinal) = match self.proposed.take() {
            Some((id, plan_id, ordinal, _)) => (id, plan_id, ordinal),
            None => {
                let id = ItemId::new(format!("{}:proposed-plan", self.turn_id));
                let ordinal = self.ordinal;
                self.ordinal += 1;
                (id.clone(), PlanId::new(id.as_str()), ordinal)
            }
        };
        self.proposed = Some((id.clone(), plan_id.clone(), ordinal, markdown.clone()));
        let mut item = self.item(
            id,
            None,
            TurnItemStatus::Completed,
            None,
            None,
            TurnItemBody::ProposedPlan {
                plan_id,
                markdown,
                streaming: false,
            },
        );
        // `item` took the next ordinal; the plan keeps the one it was first given.
        self.ordinal -= 1;
        item.ordinal = ordinal;
        out.push(self.completed(item));
    }

    /// v1 `lastProposedPlanMarkdown` (adapter.ts:1252-1258): the plan captured in this turn.
    pub fn last_proposed_plan(&self) -> Option<String> {
        self.proposed
            .as_ref()
            .map(|(_, _, _, markdown)| markdown.clone())
    }

    /// v1 `hydratedRegisteredMonitor` (adapter.ts:2558-2621): the tool call reports on a background
    /// task this turn registered. Such a poll resembles subagent hydration and is not one.
    pub fn reports_on_registered_background_task(
        &self,
        flavor: &dyn AcpFlavor,
        tool: &ToolState,
    ) -> bool {
        let own = flavor.background_task_id(tool);
        flavor.background_task_completions(tool).iter().any(|c| {
            own.as_deref() == Some(c.task_id.as_str())
                || self
                    .background_tasks
                    .iter()
                    .any(|(task, _)| *task == c.task_id)
        })
    }

    fn background_tool_index(&self, task_id: &str) -> Option<usize> {
        let tool_id = self
            .background_tasks
            .iter()
            .find(|(task, _)| task == task_id)
            .map(|(_, tool)| tool.clone())?;
        self.tools.iter().position(|t| t.tool_call_id == tool_id)
    }

    /// After a tool call merged: plan files, background tasks, then the tool itself (v1 `emitTool`,
    /// adapter.ts:2474-2642, with the plan capture of adapter.ts:3257-3264). Subagent tool calls
    /// never reach the projector: [crate::subagents::SubagentTracker] takes them first.
    fn after_tool_update(&mut self, tool_call_id: &str, out: &mut Vec<EngineEvent>) {
        let Some(index) = self
            .tools
            .iter()
            .position(|t| t.tool_call_id == tool_call_id)
        else {
            return;
        };
        let tool = self.tools[index].clone();
        let Some(hooks) = self
            .hooks
            .clone()
            .filter(|_| !tool.is_screen && !tool.is_code_run)
        else {
            if tool.is_terminal() {
                self.write_tool(index, None, out);
            } else {
                self.start_tool(index, out);
            }
            return;
        };
        let flavor = &hooks.0;
        if let Some(markdown) = flavor.proposed_plan_markdown(&tool, &self.launch_env)
            && !markdown.is_empty()
        {
            self.proposed_plan(markdown, out);
        }
        if let Some(task_id) = flavor.background_task_id(&tool) {
            if !self
                .background_tasks
                .iter()
                .any(|(task, _)| *task == task_id)
            {
                self.background_tasks
                    .push((task_id.clone(), tool.tool_call_id.clone()));
            }
            if flavor.is_persistent_background_tool(&tool) {
                self.persistent_tasks.insert(task_id);
            }
        }
        for completion in flavor.background_task_completions(&tool) {
            if completion.status != BackgroundStatus::Running {
                self.awaiting_hydration.remove(&completion.task_id);
            }
            if let Some(target) = self.background_tool_index(&completion.task_id)
                && self.tools[target].tool_call_id != tool.tool_call_id
            {
                self.hydrate_background_tool(target, &completion, out);
            }
        }
        if tool.is_terminal() {
            self.write_tool(index, None, out);
        } else {
            self.start_tool(index, out);
        }
    }

    /// v1 adapter.ts:2581-2615: a poll or kill reports on a registered background tool.
    fn hydrate_background_tool(
        &mut self,
        index: usize,
        completion: &BackgroundMutation,
        out: &mut Vec<EngineEvent>,
    ) {
        let tool = &mut self.tools[index];
        tool.status = Some(
            match completion.status {
                BackgroundStatus::Running => "in_progress",
                BackgroundStatus::Failed => "failed",
                BackgroundStatus::Completed => "completed",
            }
            .into(),
        );
        if !completion.append_output.is_empty() {
            let empty = tool_output_text(tool).is_none();
            put_tool_output(tool, &completion.append_output, !empty);
        }
        if completion.status != BackgroundStatus::Running {
            self.ended_tasks.insert(completion.task_id.clone());
            self.write_tool(index, None, out);
        }
    }

    /// v1 adapter.ts:4047-4111.
    fn injected_user_text(&mut self, text: &str) {
        let Some(hooks) = self.hooks.clone() else {
            return;
        };
        for mutation in hooks.0.background_tool_mutations(text) {
            let Some(index) = self.background_tool_index(&mutation.task_id) else {
                continue;
            };
            // An ended monitor stays open until its output is hydrated or the task ends.
            if mutation.status != BackgroundStatus::Running {
                self.awaiting_hydration.insert(mutation.task_id.clone());
            }
            let tool = &mut self.tools[index];
            tool.status = Some("in_progress".into());
            put_tool_output(tool, &mutation.append_output, true);
        }
    }

    /// A structured background task start or end (v1 `applyBackgroundTaskMutation` and
    /// `finishRegisteredBackgroundTool`, adapter.ts:3187-3213,5480-5530).
    pub fn background_task(
        &mut self,
        task_id: &str,
        status: BackgroundStatus,
        output: Option<&str>,
        out: &mut Vec<EngineEvent>,
    ) {
        if status == BackgroundStatus::Running {
            self.ended_tasks.remove(task_id);
            return;
        }
        self.ended_tasks.insert(task_id.to_owned());
        self.awaiting_hydration.remove(task_id);
        let Some(index) = self.background_tool_index(task_id) else {
            return;
        };
        if !running_status(self.tools[index].status.as_deref()) {
            return;
        }
        let tool = &mut self.tools[index];
        tool.status = Some(
            if status == BackgroundStatus::Failed {
                "failed"
            } else {
                "completed"
            }
            .into(),
        );
        if let Some(output) = output {
            put_tool_output(tool, output, false);
        }
        self.write_tool(index, None, out);
    }

    /// End every registered background task that has not ended with `status`:
    /// used when the background command hold expires (`Completed`) or when the runtime exits
    /// (`Failed`).
    pub fn end_background_tasks_with(
        &mut self,
        status: BackgroundStatus,
        out: &mut Vec<EngineEvent>,
    ) {
        let tasks: Vec<String> = self
            .background_tasks
            .iter()
            .map(|(task, _)| task.clone())
            .filter(|task| !self.ended_tasks.contains(task))
            .collect();
        for task in tasks {
            self.background_task(&task, status, None, out);
        }
        self.awaiting_hydration.clear();
    }

    /// End every registered background task that has not ended (its tool closes as completed):
    /// nothing will report them any more (the Antigravity background command hold expired).
    pub fn end_background_tasks(&mut self, out: &mut Vec<EngineEvent>) {
        self.end_background_tasks_with(BackgroundStatus::Completed, out);
    }

    /// Clear deferred background tracking state without altering already-emitted items (used on
    /// settled-turn Stop before `finish(TurnItemStatus::Interrupted)`).
    pub fn clear_background_tracking(&mut self) {
        self.awaiting_hydration.clear();
        self.background_tasks.clear();
        self.persistent_tasks.clear();
    }

    /// v1 `hasAcpDeferredBackgroundWork` (deferredBackground.ts:13-43) for flavors without
    /// `toolOutlivesPrompt` / `wakeOnDetachedRequest`: hydration still owed or a non-persistent
    /// background task still running. Running subagents are the tracker's
    /// ([crate::subagents::SubagentTracker::blocks_turn]); the driver asks both.
    pub fn has_deferred_background_work(&self) -> bool {
        if !self.awaiting_hydration.is_empty() {
            return true;
        }
        for (task_id, tool_id) in &self.background_tasks {
            if self.persistent_tasks.contains(task_id) || self.ended_tasks.contains(task_id) {
                continue;
            }
            if self
                .tool(tool_id)
                .is_some_and(|tool| running_status(tool.status.as_deref()))
            {
                return true;
            }
        }
        false
    }

    /// Close everything at the end of the prompt. Open tools take `open_tool_status`, and a tool
    /// shown running is closed under its id (v1 `terminalizeOpenRunOwnedItems`,
    /// adapter.ts:6301-6311).
    pub fn finish(&mut self, open_tool_status: TurnItemStatus, out: &mut Vec<EngineEvent>) {
        self.close_segments(out);
        for index in 0..self.tools.len() {
            self.write_tool(index, Some(open_tool_status.clone()), out);
        }
        if let Some((plan_id, steps)) = self.plan.take()
            && !steps.is_empty()
        {
            let id = ItemId::new(plan_id.as_str());
            let item = self.item(
                id,
                None,
                TurnItemStatus::Completed,
                None,
                None,
                TurnItemBody::TodoList {
                    plan_id,
                    steps,
                    explanation: None,
                },
            );
            out.push(self.completed(item));
        }
    }
}

/// Text of an ACP content block (v1 `acpContentBlockDisplayText` for text blocks).
pub fn content_text(content: Option<&Value>) -> Option<String> {
    let content = content?;
    match content.get("type").and_then(Value::as_str) {
        Some("text") | None => content
            .get("text")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(str::to_owned),
        Some("resource_link") => text_field(content, "uri"),
        _ => None,
    }
}

/// Text of a `user_message_chunk` (single content block) or ACP v2 `user_message` (array of
/// content blocks).
pub fn user_message_text(content: Option<&Value>) -> Option<String> {
    let content = content?;
    if let Some(items) = content.as_array() {
        let joined: Vec<String> = items
            .iter()
            .filter_map(|block| content_text(Some(block)))
            .collect();
        return (!joined.is_empty()).then(|| joined.join("\n"));
    }
    content_text(Some(content))
}

fn plan_steps(update: &Value) -> Vec<PlanStep> {
    update
        .get("entries")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| {
                    let text = text_field(entry, "content")?;
                    let status = match entry.get("status").and_then(Value::as_str) {
                        Some("in_progress") => PlanStepStatus::Running,
                        Some("completed") => PlanStepStatus::Completed,
                        _ => PlanStepStatus::Pending,
                    };
                    Some(PlanStep {
                        id: format!("step-{}", index + 1),
                        text,
                        status,
                        duration_anchor_at: None,
                        duration_ms: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// v1 `acpUnfinishedStopMessage` (unfinishedStop.ts:4-17).
pub fn unfinished_stop_message(stop_reason: &str) -> Option<&'static str> {
    match stop_reason {
        "refusal" => Some(
            "The agent refused this request. The agent's next turn won't include this message or its reply.",
        ),
        "max_tokens" => Some("The agent stopped because its reply reached the output token limit."),
        "max_turn_requests" => {
            Some("The agent stopped because it reached its request limit for this turn.")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn projector() -> TurnProjector {
        TurnProjector::new(ThreadId::new("t1"), "acpRegistry", "s1", "turn-1", 0)
    }

    #[test]
    fn assistant_text_streams_and_closes_at_tool() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(&json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hel"}}), &mut out);
        p.apply(&json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "lo"}}), &mut out);
        p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "ls", "kind": "execute", "status": "pending", "rawInput": {"command": ["ls", "-la"]}}), &mut out);
        p.apply(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed", "rawOutput": {"exitCode": 0, "stdout": "a"}}), &mut out);
        p.finish(TurnItemStatus::Interrupted, &mut out);
        let completed: Vec<&TurnItem> = out
            .iter()
            .filter_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } => Some(item.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(completed.len(), 2);
        assert!(
            matches!(&completed[0].body, TurnItemBody::AssistantMessage { text, .. } if text == "Hello")
        );
        match &completed[1].body {
            TurnItemBody::CommandExecution {
                input,
                output,
                exit_code,
                output_omitted,
                ..
            } => {
                assert_eq!(input, "ls -la");
                assert_eq!(*exit_code, Some(0));
                // Owner 2026-12-01: the final output is kept (the store moves it to a blob).
                assert_eq!(output.as_deref(), Some("a"));
                assert_eq!(*output_omitted, None);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(p.answer, "Hello");
    }

    #[test]
    fn thoughts_stream_as_reasoning_and_close_as_a_reasoning_item() {
        // Review P3-T: thoughts streamed as assistant text, so the live UI and a side chat's
        // "(still writing)" answer showed the agent's reasoning.
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(&json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "Think"}}), &mut out);
        p.apply(&json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "ing"}}), &mut out);
        p.apply(&json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Done"}}), &mut out);
        p.finish(TurnItemStatus::Completed, &mut out);
        let reasoning: Vec<(&ItemId, &str)> = out
            .iter()
            .filter_map(|e| match e {
                EngineEvent::ContentDelta {
                    item_id,
                    stream_kind: ContentStreamKind::ReasoningText,
                    text,
                    ..
                } => Some((item_id, text.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(reasoning.len(), 2, "{out:?}");
        assert_eq!((reasoning[0].1, reasoning[1].1), ("Think", "ing"));
        let assistant: Vec<&str> = out
            .iter()
            .filter_map(|e| match e {
                EngineEvent::TextDelta { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(assistant, vec!["Done"]);
        let completed: Vec<&TurnItem> = out
            .iter()
            .filter_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } => Some(item.as_ref()),
                _ => None,
            })
            .collect();
        // Reasoning deltas use the reasoning item's id, then that item completes.
        assert_eq!(&completed[0].id, reasoning[0].0);
        assert!(
            matches!(&completed[0].body, TurnItemBody::Reasoning { text, .. } if text == "Thinking")
        );
        assert!(
            matches!(&completed[1].body, TurnItemBody::AssistantMessage { text, .. } if text == "Done")
        );
        assert_eq!(p.answer, "Done");
    }

    #[test]
    fn open_tools_take_turn_end_status_and_plan_is_written() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "e1", "title": "Edit a.rs", "kind": "edit", "content": [{"type": "diff", "path": "/w/a.rs", "oldText": "a\nb", "newText": "a\nc\nd"}]}), &mut out);
        p.apply(&json!({"sessionUpdate": "plan", "entries": [{"content": "Do it", "status": "in_progress", "priority": "high"}]}), &mut out);
        p.finish(TurnItemStatus::Interrupted, &mut out);
        let items: Vec<&TurnItem> = out
            .iter()
            .filter_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } => Some(item.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(items[0].status, TurnItemStatus::Interrupted);
        match &items[0].body {
            TurnItemBody::FileChange {
                file_name,
                additions,
                deletions,
                ..
            } => {
                assert_eq!(file_name, "/w/a.rs");
                assert_eq!((*additions, *deletions), (Some(2), Some(1)));
            }
            other => panic!("{other:?}"),
        }
        assert!(
            matches!(&items[1].body, TurnItemBody::TodoList { steps, .. } if steps[0].status == PlanStepStatus::Running)
        );
    }

    #[test]
    fn rfc3339() {
        assert_eq!(rfc3339_ms(0), "1970-01-01T00:00:00.000Z");
    }

    /// Final review finding 16 (v1 keeps the diff itself, runtimeModel.ts:385-394): line counts
    /// follow line order, and a diff too large to count leaves the counts out.
    #[test]
    fn reordered_lines_count_as_changes() {
        let edit = |old: &str, new: &str| ToolState {
            tool_call_id: "e".into(),
            kind: Some("edit".into()),
            status: Some("completed".into()),
            content: Some(
                json!([{"type": "diff", "path": "/w/a.txt", "oldText": old, "newText": new}]),
            ),
            ..ToolState::default()
        };
        let counts = |state: &ToolState| match tool_body(state) {
            TurnItemBody::FileChange {
                additions,
                deletions,
                ..
            } => (additions, deletions),
            other => panic!("{other:?}"),
        };
        assert_eq!(counts(&edit("a\nb\n", "b\na\n")), (Some(1), Some(1)));
        assert_eq!(counts(&edit("a\nb\nc\n", "a\nx\nc\n")), (Some(1), Some(1)));
        let old: String = (0..3000).map(|i| format!("old {i}\n")).collect();
        let new: String = (0..3000).map(|i| format!("new {i}\n")).collect();
        assert_eq!(counts(&edit(&old, &new)), (None, None));
    }

    // Gap audit G19: v1 keys text segments by messageId (adapter.ts:1509-1537, :3966) and a tool
    // closes only a segment without one (adapter.ts:2480-2483).
    fn chunk(kind: &str, text: &str, message_id: Option<&str>) -> Value {
        let mut update = json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}});
        if let Some(id) = message_id {
            update["messageId"] = json!(id);
        }
        update
    }

    fn tool_between(p: &mut TurnProjector, out: &mut Vec<EngineEvent>) {
        p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "Read a.rs", "kind": "read", "status": "pending"}), out);
        p.apply(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "in_progress"}), out);
        p.apply(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed"}), out);
    }

    /// (ordinal, text) of each completed assistant (or reasoning) item, in event order.
    fn texts(out: &[EngineEvent], reasoning: bool) -> Vec<(u32, String)> {
        out.iter()
            .filter_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } => match &item.body {
                    TurnItemBody::AssistantMessage { text, .. } if !reasoning => {
                        Some((item.ordinal, text.clone()))
                    }
                    TurnItemBody::Reasoning { text, .. } if reasoning => {
                        Some((item.ordinal, text.clone()))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    fn tool_ordinal(out: &[EngineEvent]) -> u32 {
        out.iter()
            .find_map(|e| match e {
                EngineEvent::ItemStarted { item, .. } => Some(item.ordinal),
                _ => None,
            })
            .expect("tool shown running")
    }

    #[test]
    fn assistant_text_with_one_message_id_stays_one_item_across_a_tool() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &chunk("agent_message_chunk", "Hello ", Some("m1")),
            &mut out,
        );
        tool_between(&mut p, &mut out);
        p.apply(&chunk("agent_message_chunk", "world", Some("m1")), &mut out);
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, false);
        assert_eq!(items.len(), 1, "{out:?}");
        assert_eq!(items[0].1, "Hello world");
        // v1 resolveItemOrdinal (adapter.ts:1115-1122) fixes the place at the first emission:
        // the message stays above the tool row it continues across.
        assert!(items[0].0 < tool_ordinal(&out), "{out:?}");
        let delta_ids: HashSet<&ItemId> = out
            .iter()
            .filter_map(|e| match e {
                EngineEvent::TextDelta { item_id, .. } => Some(item_id),
                _ => None,
            })
            .collect();
        assert_eq!(delta_ids.len(), 1);
        assert_eq!(p.answer, "Hello world");
    }

    #[test]
    fn assistant_text_without_message_id_still_closes_at_a_tool() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(&chunk("agent_message_chunk", "Hello ", None), &mut out);
        tool_between(&mut p, &mut out);
        p.apply(&chunk("agent_message_chunk", "world", None), &mut out);
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, false);
        let tool = tool_ordinal(&out);
        assert_eq!(
            items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            vec!["Hello ", "world"]
        );
        assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
    }

    #[test]
    fn thoughts_with_one_message_id_stay_one_item_across_a_tool() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(&chunk("agent_thought_chunk", "Think", Some("r1")), &mut out);
        tool_between(&mut p, &mut out);
        p.apply(&chunk("agent_thought_chunk", "ing", Some("r1")), &mut out);
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, true);
        assert_eq!(items.len(), 1, "{out:?}");
        assert_eq!(items[0].1, "Thinking");
        assert!(items[0].0 < tool_ordinal(&out));
        // Reasoning keeps streaming as reasoning (P3-T), under the one item's id.
        let ids: HashSet<&ItemId> = out
            .iter()
            .filter_map(|e| match e {
                EngineEvent::ContentDelta {
                    item_id,
                    stream_kind: ContentStreamKind::ReasoningText,
                    ..
                } => Some(item_id),
                EngineEvent::TextDelta { .. } => panic!("reasoning streamed as assistant text"),
                _ => None,
            })
            .collect();
        assert_eq!(ids.len(), 1);

        let mut p = projector();
        let mut out = Vec::new();
        p.apply(&chunk("agent_thought_chunk", "Think", None), &mut out);
        tool_between(&mut p, &mut out);
        p.apply(&chunk("agent_thought_chunk", "ing", None), &mut out);
        p.finish(TurnItemStatus::Completed, &mut out);
        assert_eq!(texts(&out, true).len(), 2, "{out:?}");
    }

    #[test]
    fn another_message_id_after_a_tool_starts_a_new_item() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &chunk("agent_message_chunk", "Hello ", Some("m1")),
            &mut out,
        );
        tool_between(&mut p, &mut out);
        p.apply(&chunk("agent_message_chunk", "world", Some("m2")), &mut out);
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, false);
        let tool = tool_ordinal(&out);
        assert_eq!(
            items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            vec!["Hello ", "world"]
        );
        // m1 keeps its place above the tool; m2 opens below it.
        assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
    }

    #[test]
    fn a_first_chunk_without_message_id_takes_the_first_later_id() {
        // v1 adapter.ts:1532-1535: agents may omit the first messageId.
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(&chunk("agent_message_chunk", "Hello ", None), &mut out);
        p.apply(
            &chunk("agent_message_chunk", "there ", Some("m1")),
            &mut out,
        );
        tool_between(&mut p, &mut out);
        p.apply(&chunk("agent_message_chunk", "world", Some("m1")), &mut out);
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, false);
        assert_eq!(items.len(), 1, "{out:?}");
        assert_eq!(items[0].1, "Hello there world");
    }

    #[test]
    fn a_markdown_link_cut_by_a_tool_call_stays_whole() {
        // The shape of the Dev split (synthetic chunks): one message, cut mid-URL by a tool.
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &chunk(
                "agent_message_chunk",
                "See [the thread](conversation://b0575585-8fc2-439d-b246-7",
                Some("m1"),
            ),
            &mut out,
        );
        tool_between(&mut p, &mut out);
        p.apply(
            &chunk("agent_message_chunk", "6b93df9ee41)).", Some("m1")),
            &mut out,
        );
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, false);
        assert_eq!(items.len(), 1, "{out:?}");
        assert!(
            items[0]
                .1
                .contains("(conversation://b0575585-8fc2-439d-b246-76b93df9ee41)"),
            "{:?}",
            items[0].1
        );
    }

    // Owner decision G19 (deliberate v1 delta): a segment without a messageId that a tool cuts
    // inside an unfinished markdown construct stays open until the construct closes.

    /// Ordinal of every tool row started, in event order.
    fn tool_ordinals(out: &[EngineEvent]) -> Vec<u32> {
        out.iter()
            .filter_map(|e| match e {
                EngineEvent::ItemStarted { item, .. } => Some(item.ordinal),
                _ => None,
            })
            .collect()
    }

    fn delta_item_ids(out: &[EngineEvent]) -> Vec<ItemId> {
        out.iter()
            .filter_map(|e| match e {
                EngineEvent::TextDelta { item_id, .. } => Some(item_id.clone()),
                EngineEvent::ContentDelta { item_id, .. } => Some(item_id.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_id_less_link_cut_by_a_tool_stays_whole_above_the_tool_row() {
        // thr_efa572a4's shape (synthetic chunks; agy 1.5.20 sends no messageId).
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &chunk(
                "agent_message_chunk",
                "Done (see [b0575585](conversation://b0575585-8fc2-439d-b246-7",
                None,
            ),
            &mut out,
        );
        tool_between(&mut p, &mut out);
        p.apply(
            &chunk("agent_message_chunk", "6b93df9ee41)) more text", None),
            &mut out,
        );
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, false);
        // Deltas are appended whole, and this one ends mid-word (no boundary), so " more text"
        // belongs to the held segment, which the turn end closes.
        assert_eq!(
            items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            vec![
                "Done (see [b0575585](conversation://b0575585-8fc2-439d-b246-76b93df9ee41)) more text"
            ],
            "{out:?}"
        );
        assert!(items[0].0 < tool_ordinal(&out), "{out:?}");
        let ids = delta_item_ids(&out);
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[0], ids[1], "one item id for every delta");
        let completions = out
            .iter()
            .filter(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if item.id == ids[0]))
            .count();
        assert_eq!(completions, 1);
    }

    #[test]
    fn a_held_segment_closes_when_its_construct_closes_and_later_text_goes_below_the_tool() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &chunk(
                "agent_message_chunk",
                "Read [the thread](conversation://ab",
                None,
            ),
            &mut out,
        );
        tool_between(&mut p, &mut out);
        p.apply(&chunk("agent_message_chunk", "cd) now. ", None), &mut out);
        p.apply(&chunk("agent_message_chunk", "Next step.", None), &mut out);
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, false);
        let tool = tool_ordinal(&out);
        assert_eq!(
            items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            vec!["Read [the thread](conversation://abcd) now. ", "Next step."],
            "{out:?}"
        );
        assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
    }

    #[test]
    fn inline_code_cut_by_a_tool_stays_whole() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(&chunk("agent_message_chunk", "Run `cargo", None), &mut out);
        tool_between(&mut p, &mut out);
        p.apply(&chunk("agent_message_chunk", " test`", None), &mut out);
        p.apply(&chunk("agent_message_chunk", "Then done.", None), &mut out);
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, false);
        let tool = tool_ordinal(&out);
        // The closing backtick is a construct boundary: the segment closes there.
        assert_eq!(
            items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            vec!["Run `cargo test`", "Then done."],
            "{out:?}"
        );
        assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
    }

    #[test]
    fn a_code_fence_cut_by_a_tool_stays_whole() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &chunk("agent_message_chunk", "Here:\n```rust\nfn main() {", None),
            &mut out,
        );
        tool_between(&mut p, &mut out);
        p.apply(&chunk("agent_message_chunk", "}\n```\n", None), &mut out);
        p.apply(&chunk("agent_message_chunk", "After.", None), &mut out);
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, false);
        let tool = tool_ordinal(&out);
        assert_eq!(
            items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            vec!["Here:\n```rust\nfn main() {}\n```\n", "After."],
            "{out:?}"
        );
        assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
    }

    #[test]
    fn id_less_thoughts_cut_inside_inline_code_stay_whole() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(&chunk("agent_thought_chunk", "Check `fo", None), &mut out);
        tool_between(&mut p, &mut out);
        p.apply(&chunk("agent_thought_chunk", "o` first ", None), &mut out);
        p.apply(&chunk("agent_thought_chunk", "Later.", None), &mut out);
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, true);
        let tool = tool_ordinal(&out);
        assert_eq!(
            items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            vec!["Check `foo` first ", "Later."],
            "{out:?}"
        );
        assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
        assert!(
            !out.iter()
                .any(|e| matches!(e, EngineEvent::TextDelta { .. })),
            "reasoning streamed as assistant text"
        );
    }

    #[test]
    fn plain_text_at_a_sentence_boundary_still_splits_at_the_tool() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &chunk("agent_message_chunk", "I will read [a] and a.rs now.", None),
            &mut out,
        );
        tool_between(&mut p, &mut out);
        p.apply(
            &chunk("agent_message_chunk", "It is short.", None),
            &mut out,
        );
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, false);
        let tool = tool_ordinal(&out);
        assert_eq!(
            items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            vec!["I will read [a] and a.rs now.", "It is short."]
        );
        assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
    }

    #[test]
    fn a_held_segment_closes_at_the_2_kb_bound() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(&chunk("agent_message_chunk", "Open `code", None), &mut out);
        tool_between(&mut p, &mut out);
        let piece = "x".repeat(100);
        for _ in 0..30 {
            p.apply(&chunk("agent_message_chunk", &piece, None), &mut out);
        }
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, false);
        let tool = tool_ordinal(&out);
        assert_eq!(items.len(), 2, "{out:?}");
        // 21 deltas of 100 bytes reach 2048: the held segment closes after the 21st.
        assert_eq!(items[0].1, format!("Open `code{}", "x".repeat(2100)));
        assert_eq!(items[1].1, "x".repeat(900));
        assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
    }

    #[test]
    fn the_turn_end_closes_a_held_segment() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &chunk("agent_message_chunk", "Open https://example.com/a", None),
            &mut out,
        );
        tool_between(&mut p, &mut out);
        p.apply(&chunk("agent_message_chunk", "/b", None), &mut out);
        assert!(texts(&out, false).is_empty(), "still held: {out:?}");
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, false);
        assert_eq!(
            items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            vec!["Open https://example.com/a/b"]
        );
        assert!(items[0].0 < tool_ordinal(&out), "{out:?}");
    }

    #[test]
    fn a_held_segment_spans_a_second_tool_while_unfinished() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &chunk("agent_message_chunk", "See [docs](https://x", None),
            &mut out,
        );
        tool_between(&mut p, &mut out);
        p.apply(&chunk("agent_message_chunk", "/y", None), &mut out);
        p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c2", "title": "ls", "kind": "read", "status": "pending"}), &mut out);
        p.apply(&chunk("agent_message_chunk", ") ok ", None), &mut out);
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, false);
        assert_eq!(
            items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            vec!["See [docs](https://x/y) ok "]
        );
        let tools = tool_ordinals(&out);
        assert_eq!(tools.len(), 2);
        assert!(items[0].0 < tools[0] && tools[0] < tools[1], "{out:?}");
    }

    #[test]
    fn a_named_segment_with_an_unfinished_construct_is_unchanged() {
        // v1 rule: a messageId keeps one item across tools, closed or not.
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &chunk("agent_message_chunk", "Run `a", Some("m1")),
            &mut out,
        );
        tool_between(&mut p, &mut out);
        p.apply(
            &chunk("agent_message_chunk", "` now. ", Some("m1")),
            &mut out,
        );
        p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c2", "title": "ls", "kind": "read", "status": "pending"}), &mut out);
        p.apply(&chunk("agent_message_chunk", "More.", Some("m1")), &mut out);
        p.apply(
            &chunk("agent_message_chunk", "Other.", Some("m2")),
            &mut out,
        );
        p.finish(TurnItemStatus::Completed, &mut out);
        let items = texts(&out, false);
        assert_eq!(
            items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            vec!["Run `a` now. More.", "Other."]
        );
        let tools = tool_ordinals(&out);
        assert!(items[0].0 < tools[0] && tools[1] < items[1].0, "{out:?}");
    }

    #[test]
    fn markdown_scan_reports_unfinished_constructs() {
        let unfinished = |text: &str| {
            let mut scan = MarkdownScan::new();
            scan.feed(text);
            scan.unfinished()
        };
        for text in [
            "see [lab",
            "see [label](http://x",
            "see [label](a(b)",
            "run `x",
            "run ``a ` b",
            "```sh\nls",
            "  ```",
            "go to https://example.com/path",
        ] {
            assert!(unfinished(text), "{text:?}");
        }
        for text in [
            "plain text.",
            "see [label](http://x).",
            "[1] and [2]",
            "run `x` ok",
            "``a ` b``",
            "```sh\nls\n```\n",
            "go to https://example.com now",
            "a [b\n\nnew paragraph",
            "escaped \\[ bracket",
            "time 10:30 / 2",
        ] {
            assert!(!unfinished(text), "{text:?}");
        }
    }

    /// The ItemStarted and ItemCompleted items of one projector run.
    fn started_and_completed(out: &[EngineEvent]) -> (Vec<TurnItem>, Vec<TurnItem>) {
        let mut started = Vec::new();
        let mut completed = Vec::new();
        for event in out {
            match event {
                EngineEvent::ItemStarted { item, .. } => started.push(item.as_ref().clone()),
                EngineEvent::ItemCompleted { item, .. } => completed.push(item.as_ref().clone()),
                _ => {}
            }
        }
        (started, completed)
    }

    /// Owner 2026-12-01 (PART1.md data rule): a finished command's final output reaches
    /// ItemCompleted; the running row keeps carrying none.
    #[test]
    fn command_output_reaches_completion_and_running_row_has_none() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "make", "kind": "execute", "status": "in_progress", "rawInput": {"command": "make"},
            "content": [{"type": "content", "content": {"type": "text", "text": "PARTIAL_LINE"}}]}), &mut out);
        p.apply(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": "built ok\nFINAL_LINE"}}], "rawOutput": {"exitCode": 0}}), &mut out);
        let (started, completed) = started_and_completed(&out);
        assert_eq!(started.len(), 1);
        assert!(
            matches!(
                &started[0].body,
                TurnItemBody::CommandExecution {
                    output: None,
                    output_omitted: None,
                    ..
                }
            ),
            "{:?}",
            started[0].body
        );
        assert!(
            !serde_json::to_string(&started[0])
                .unwrap()
                .contains("PARTIAL_LINE")
        );
        assert_eq!(completed.len(), 1);
        match &completed[0].body {
            TurnItemBody::CommandExecution {
                output,
                output_omitted,
                exit_code,
                ..
            } => {
                assert_eq!(output.as_deref(), Some("built ok\nFINAL_LINE"));
                assert_eq!(*output_omitted, None);
                assert_eq!(*exit_code, Some(0));
            }
            other => panic!("{other:?}"),
        }
        // Grok's Bash shape: the text sits in rawOutput only (v1 textFromUnknown).
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "g1", "kind": "execute", "status": "completed", "rawInput": {"command": "false"},
            "rawOutput": {"type": "bash", "exitCode": 1, "output": "boom"}}), &mut out);
        let (_, completed) = started_and_completed(&out);
        assert!(
            matches!(&completed[0].body,
            TurnItemBody::CommandExecution { output: Some(o), .. } if o == "boom"),
            "{:?}",
            completed[0].body
        );
    }

    /// A DynamicTool's and an MCP call's result are kept; the MCP row keeps its target-only input.
    #[test]
    fn dynamic_and_mcp_tool_results_are_kept() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "d1", "title": "lookup", "status": "completed",
            "rawInput": {"q": "x"}, "rawOutput": "DYNAMIC_RESULT"}), &mut out);
        p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "m1", "status": "completed",
            "rawInput": {"ServerName": "goat", "ToolName": "goat_call", "Arguments": {"path": "memory.recall", "args": {"query": "ARG_CANARY"}}},
            "rawOutput": {"result": {"content": [{"type": "text", "text": "MCP_RESULT"}]}}}), &mut out);
        let (_, completed) = started_and_completed(&out);
        assert_eq!(completed.len(), 2);
        assert!(
            matches!(&completed[0].body,
            TurnItemBody::DynamicTool { output: Some(Value::String(o)), output_omitted: None, .. } if o == "DYNAMIC_RESULT"),
            "{:?}",
            completed[0].body
        );
        match &completed[1].body {
            TurnItemBody::DynamicTool {
                input,
                output,
                output_omitted,
                ..
            } => {
                assert_eq!(input, &json!({"path": "memory.recall"}));
                assert_eq!(
                    output.as_ref(),
                    Some(&json!([{"type": "text", "text": "MCP_RESULT"}]))
                );
                assert_eq!(*output_omitted, None);
            }
            other => panic!("{other:?}"),
        }
        assert!(
            !serde_json::to_string(&completed[1])
                .unwrap()
                .contains("ARG_CANARY")
        );
    }

    /// Flavor images join a finished row's output in the shapes the host intake and clients read,
    /// the text stays, the per-row image bound holds, and an omitted output stays omitted.
    #[test]
    fn tool_images_join_the_output_beside_its_text() {
        let image = json!({"type": "image", "mimeType": "image/png", "data": "AAAA"});
        let row = |output: Option<Value>, omitted: Option<bool>| TurnItemBody::DynamicTool {
            tool_name: Some("t".into()),
            input: json!({}),
            output,
            output_omitted: omitted,
            tool_summary: None,
            output_meta: None,
        };
        let output_of = |body: TurnItemBody| match body {
            TurnItemBody::DynamicTool { output, .. } => output,
            _ => unreachable!(),
        };
        let mut body = row(Some(json!("saved")), None);
        append_tool_images(&mut body, vec![image.clone()]);
        assert_eq!(
            output_of(body),
            Some(json!([{"type": "text", "text": "saved"}, image]))
        );

        let mut body = row(
            Some(
                json!({"content": [{"type": "text", "text": "a"}], "structuredContent": {"k": 1}}),
            ),
            None,
        );
        append_tool_images(&mut body, vec![image.clone()]);
        assert_eq!(
            output_of(body),
            Some(
                json!({"content": [{"type": "text", "text": "a"}, image], "structuredContent": {"k": 1}})
            )
        );

        let mut body = row(Some(json!({"k": 1})), None);
        append_tool_images(&mut body, vec![image.clone()]);
        assert_eq!(
            output_of(body),
            Some(json!({"content": [image], "structuredContent": {"k": 1}}))
        );

        let mut body = row(
            Some(json!([image, image, image, image, image, image, image])),
            None,
        );
        append_tool_images(&mut body, vec![image.clone(), image.clone()]);
        assert_eq!(
            output_of(body).unwrap().as_array().unwrap().len(),
            MAX_TOOL_ROW_IMAGES
        );

        let mut body = row(None, Some(true));
        append_tool_images(&mut body, vec![image.clone()]);
        assert_eq!(output_of(body), None);
    }

    /// The session's GOAT MCP token, the instance home and credential rules are applied to output.
    #[test]
    fn tool_output_is_redacted() {
        let redaction = crate::tool_redaction::ToolRedaction::new(
            "goat-mcp-TOKEN-1234",
            Some(std::path::Path::new("/nonexistent/instance-home")),
        );
        let mut p = projector().with_redaction(Arc::new(redaction));
        let mut out = Vec::new();
        p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "kind": "execute", "status": "completed", "rawInput": {"command": "env"},
            "content": [{"type": "content", "content": {"type": "text",
                "text": "t=goat-mcp-TOKEN-1234 at /nonexistent/instance-home/.config\nAuthorization: Bearer abc.def.ghi"}}]}), &mut out);
        p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "m1", "status": "completed",
            "rawInput": {"ServerName": "goat", "ToolName": "goat_call", "Arguments": {"path": "memory.recall"}},
            "rawOutput": {"result": {"structuredContent": {"apiKey": "VALUE_CANARY", "note": "goat-mcp-TOKEN-1234"}}}}), &mut out);
        let (_, completed) = started_and_completed(&out);
        let json = serde_json::to_string(&completed).unwrap();
        for leak in [
            "goat-mcp-TOKEN-1234",
            "/nonexistent/instance-home",
            "abc.def.ghi",
            "VALUE_CANARY",
        ] {
            assert!(!json.contains(leak), "{leak} in {json}");
        }
        match &completed[0].body {
            TurnItemBody::CommandExecution {
                output: Some(o), ..
            } => {
                assert!(o.contains("t=[redacted] at <instance home>/.config"), "{o}");
            }
            other => panic!("{other:?}"),
        }
    }

    /// The body of one completed tool call, through a projector whose output bound is `bound`
    /// (None: the real [TOOL_OUTPUT_READ_MAX_BYTES]).
    fn completed_body(update: Value, bound: Option<usize>) -> TurnItemBody {
        let mut p = projector();
        if let Some(bound) = bound {
            p = p.with_output_read_max_bytes(bound);
        }
        let mut out = Vec::new();
        p.apply(&update, &mut out);
        let (_, completed) = started_and_completed(&out);
        completed[0].body.clone()
    }

    fn command_update(output: &str) -> Value {
        json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "kind": "execute",
            "status": "completed", "rawInput": {"command": "cat"}, "rawOutput": {"stdout": output}})
    }

    fn dynamic_update(raw_output: Value) -> Value {
        json!({"sessionUpdate": "tool_call", "toolCallId": "d1", "title": "dump",
            "status": "completed", "rawOutput": raw_output})
    }

    /// (output, outputOmitted) of a completed command.
    fn command_output(output: &str, bound: Option<usize>) -> (Option<String>, Option<bool>) {
        match completed_body(command_update(output), bound) {
            TurnItemBody::CommandExecution {
                output,
                output_omitted,
                ..
            } => (output, output_omitted),
            other => panic!("{other:?}"),
        }
    }

    /// (output, outputOmitted) of a completed dynamic tool.
    fn dynamic_output(raw_output: Value, bound: Option<usize>) -> (Option<Value>, Option<bool>) {
        match completed_body(dynamic_update(raw_output), bound) {
            TurnItemBody::DynamicTool {
                output,
                output_omitted,
                ..
            } => (output, output_omitted),
            other => panic!("{other:?}"),
        }
    }

    /// Under the real 64 MiB bound a command's output over 256 KiB passes whole and uncut: the
    /// store makes the one cut (its end).
    #[test]
    fn command_output_over_256_kib_passes_whole() {
        let text = format!("HEAD_CANARY{}é TAIL_END", "x".repeat(300 * 1024));
        assert_eq!(command_output(&text, None), (Some(text), None));
    }

    /// Under the real 64 MiB bound a dynamic tool's output over 8 MiB passes whole and uncut, a
    /// string and any other value alike (a value stays a value): the store makes the one cut
    /// (its start).
    #[test]
    fn dynamic_output_over_8_mib_passes_whole() {
        let text = format!("a{}é TAIL_END", "é".repeat(4 * 1024 * 1024 + 8));
        assert!(text.len() > 8 * 1024 * 1024);
        assert_eq!(dynamic_output(json!(text), None), (Some(json!(text)), None));
        let rows = json!({"rows": vec!["y".repeat(1024); 8 * 1024 + 8], "end": "TAIL_END"});
        assert!(rows.to_string().len() > 8 * 1024 * 1024);
        assert_eq!(dynamic_output(rows.clone(), None), (Some(rows), None));
    }

    /// Over the bound an output is never cut: it is omitted (no output, outputOmitted true). At
    /// the bound it passes whole. A dynamic tool's value counts its strings and keys (the
    /// store's definition), so one more key byte tips it over.
    #[test]
    fn output_over_the_bound_is_omitted_never_cut() {
        const BOUND: usize = 64 * 1024;
        let at = "x".repeat(BOUND);
        let over = "x".repeat(BOUND + 1);
        assert_eq!(command_output(&at, Some(BOUND)), (Some(at.clone()), None));
        assert_eq!(command_output(&over, Some(BOUND)), (None, Some(true)));

        assert_eq!(
            dynamic_output(json!(at), Some(BOUND)),
            (Some(json!(at)), None)
        );
        assert_eq!(dynamic_output(json!(over), Some(BOUND)), (None, Some(true)));
        // Keys count, numbers and the JSON punctuation do not.
        let rest = "y".repeat(BOUND - 1 - 3);
        let fits = json!({"k": [rest, 12345, null, true], "abc": 1});
        assert_eq!(
            dynamic_output(fits.clone(), Some(BOUND)),
            (Some(fits), None)
        );
        let rest = "y".repeat(BOUND - 1 - 3);
        let tips = json!({"kk": [rest, 12345, null, true], "abc": 1});
        assert_eq!(dynamic_output(tips, Some(BOUND)), (None, Some(true)));
    }

    /// Redaction reads the whole text before the bound is checked, and the bound counts the
    /// redacted text: a secret at the start of a command's output over 256 KiB and at the end of
    /// a tool's output is redacted, and output that only fits once redacted is kept whole.
    #[test]
    fn redaction_runs_on_the_whole_text_before_the_bound() {
        let secret = format!("ghp_{}", "A".repeat(40));
        let pad = "z".repeat(300 * 1024);
        let raw = format!("{secret} {pad}");
        let redacted = format!("[REDACTED] {pad}");
        // Over the bound as reported, within it once redacted.
        let bound = redacted.len();
        assert!(raw.len() > bound);
        assert_eq!(
            command_output(&raw, Some(bound)),
            (Some(redacted.clone()), None)
        );
        assert_eq!(command_output(&raw, Some(bound - 1)), (None, Some(true)));

        let raw = json!({"note": format!("{pad} {secret} end")});
        let redacted = json!({"note": format!("{pad} [REDACTED] end")});
        let bound = 4 + pad.len() + " [REDACTED] end".len();
        assert_eq!(
            dynamic_output(raw.clone(), Some(bound)),
            (Some(redacted), None)
        );
        assert_eq!(dynamic_output(raw, Some(bound - 1)), (None, Some(true)));
    }

    /// v1 kept a monitor's hydrated output as its output (setToolOutputText); here the output the
    /// driver put wins over the start acknowledgement in rawOutput, which otherwise comes first.
    #[test]
    fn final_output_prefers_raw_output_unless_the_driver_put_output() {
        let mut tool = ToolState::default();
        tool.merge(&json!({"rawOutput": {"text": "Monitor started (task a)"},
            "content": [{"type": "content", "content": {"type": "text", "text": "streamed"}}]}));
        assert_eq!(
            final_output_text(&tool).as_deref(),
            Some("Monitor started (task a)")
        );
        put_tool_output(&mut tool, "HYDRATED", false);
        assert_eq!(final_output_text(&tool).as_deref(), Some("HYDRATED"));
    }

    #[test]
    fn in_progress_content_diff_emits_inline_patch_mid_turn() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "ag-diff-1",
                "title": "Edit src/lib.rs",
                "kind": "edit",
                "status": "in_progress",
                "content": [{
                    "type": "diff",
                    "path": "/repo/src/lib.rs",
                    "oldText": "fn main() {\n    old();\n}\n",
                    "newText": "fn main() {\n    new_call();\n}\n"
                }]
            }),
            &mut out,
        );
        let (started, completed) = started_and_completed(&out);
        assert_eq!(started.len(), 1);
        assert!(completed.is_empty());
        assert_eq!(started[0].status, TurnItemStatus::Running);
        match &started[0].body {
            TurnItemBody::FileChange {
                file_name,
                additions,
                deletions,
                patch,
                patch_omitted,
                ..
            } => {
                assert_eq!(file_name, "/repo/src/lib.rs");
                assert_eq!((*additions, *deletions), (Some(1), Some(1)));
                assert_eq!(*patch_omitted, None);
                let patch = patch.as_deref().expect("inline patch on ItemStarted");
                assert!(
                    patch.contains("diff --git a/repo/src/lib.rs b/repo/src/lib.rs"),
                    "{patch}"
                );
                assert!(patch.contains("--- a/repo/src/lib.rs"), "{patch}");
                assert!(patch.contains("+++ b/repo/src/lib.rs"), "{patch}");
                assert!(patch.contains("@@ -1,3 +1,3 @@"), "{patch}");
                assert!(
                    patch.contains("\n-    old();\n+    new_call();\n"),
                    "{patch}"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn in_progress_raw_input_edit_synthesizes_inline_patch_mid_turn() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "ag-edit-1",
                "title": "edit_file",
                "kind": "edit",
                "status": "in_progress",
                "rawInput": {
                    "Path": "/repo/src/app.rs",
                    "StartLine": 12,
                    "Target": "let x = 1;\n",
                    "Replacement": "let x = 2;\nlet y = 3;\n"
                }
            }),
            &mut out,
        );
        let (started, completed) = started_and_completed(&out);
        assert_eq!(started.len(), 1);
        assert!(completed.is_empty());
        match &started[0].body {
            TurnItemBody::FileChange {
                file_name,
                additions,
                deletions,
                patch,
                patch_omitted,
                ..
            } => {
                assert_eq!(file_name, "/repo/src/app.rs");
                assert_eq!((*additions, *deletions), (Some(2), Some(1)));
                assert_eq!(*patch_omitted, None);
                let patch = patch.as_deref().expect("synthesized rawInput patch");
                assert!(
                    patch.contains("diff --git a/repo/src/app.rs b/repo/src/app.rs"),
                    "{patch}"
                );
                assert!(patch.contains("--- a/repo/src/app.rs"), "{patch}");
                assert!(patch.contains("+++ b/repo/src/app.rs"), "{patch}");
                assert!(patch.contains("@@ -12,1 +12,2 @@"), "{patch}");
                assert!(
                    patch.contains("-let x = 1;\n+let x = 2;\n+let y = 3;"),
                    "{patch}"
                );
            }
            other => panic!("{other:?}"),
        }

        // Also verify out-of-order multi_replace_file_content ReplacementChunks synthesis sorts
        // by StartLine and accumulates the running new-side line delta.
        let mut p2 = projector();
        let mut out2 = Vec::new();
        p2.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "ag-multi-1",
                "title": "multi_replace_file_content",
                "kind": "edit",
                "status": "in_progress",
                "rawInput": {
                    "TargetFile": "/repo/src/multi.rs",
                    "ReplacementChunks": [
                        {
                            "StartLine": 30,
                            "TargetContent": "let b = 2;\n",
                            "ReplacementContent": "let b = 20;\n"
                        },
                        {
                            "StartLine": 5,
                            "TargetContent": "let a = 1;\n",
                            "ReplacementContent": "let a = 10;\nlet a2 = 11;\nlet a3 = 12;\n"
                        }
                    ]
                }
            }),
            &mut out2,
        );
        let (started2, _) = started_and_completed(&out2);
        assert_eq!(started2.len(), 1);
        match &started2[0].body {
            TurnItemBody::FileChange {
                file_name,
                additions,
                deletions,
                patch,
                patch_omitted,
                ..
            } => {
                assert_eq!(file_name, "/repo/src/multi.rs");
                assert_eq!((*additions, *deletions), (Some(4), Some(2)));
                assert_eq!(*patch_omitted, None);
                let patch = patch.as_deref().expect("synthesized chunks patch");
                let h1 = patch.find("@@ -5,1 +5,3 @@").expect("first hunk sorted");
                let h2 = patch
                    .find("@@ -30,1 +32,1 @@")
                    .expect("second hunk shifted by +2 delta");
                assert!(h1 < h2, "hunks must be sorted by start line:\n{patch}");
                assert!(
                    patch.contains("-let a = 1;\n+let a = 10;\n+let a2 = 11;\n+let a3 = 12;"),
                    "{patch}"
                );
                assert!(patch.contains("-let b = 2;\n+let b = 20;"), "{patch}");
            }
            other => panic!("{other:?}"),
        }
    }

    /// A diff entry carrying compact hunks (v1 #4040 ACP V2 `patch: {format: "git_patch"}`, as
    /// Antigravity's oversized-diff compaction writes it) is shown as that file's inline patch.
    #[test]
    fn content_diff_with_git_patch_hunks_emits_inline_patch() {
        let mut p = projector();
        let mut out = Vec::new();
        let hunks = "@@ -247,3 +247,3 @@\n a\n-b\n+c\n d";
        p.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "ag-big-1",
                "title": "Running edit_file",
                "kind": "edit",
                "status": "completed",
                "content": [{
                    "type": "diff",
                    "path": "/w/big.ts",
                    "changes": [{"operation": "modify", "path": "/w/big.ts"}],
                    "patch": {"format": "git_patch", "text": hunks}
                }]
            }),
            &mut out,
        );
        let (_, completed) = started_and_completed(&out);
        match &completed[0].body {
            TurnItemBody::FileChange {
                additions,
                deletions,
                patch,
                patch_omitted,
                changes,
                ..
            } => {
                assert_eq!((*additions, *deletions), (Some(1), Some(1)));
                assert_eq!(*patch_omitted, None);
                assert_eq!(
                    patch.as_deref(),
                    Some(
                        "diff --git a/w/big.ts b/w/big.ts\n--- a/w/big.ts\n+++ b/w/big.ts\n@@ -247,3 +247,3 @@\n a\n-b\n+c\n d"
                    )
                );
                let changes = changes.as_ref().expect("changes");
                assert_eq!(changes.len(), 1);
                assert_eq!(
                    (changes[0].operation.as_str(), changes[0].path.as_str()),
                    ("modify", "/w/big.ts")
                );
            }
            other => panic!("{other:?}"),
        }
    }

    /// v1 #4041 `AntigravityEditLocation.ts` CANONICAL_ALIAS_ORDER: a present PascalCase field
    /// wins (`TargetContent > Target > target_content > target`, the same for the replacement),
    /// a nullish alias is skipped, and the snake/lower-case aliases are read alone too (top-level
    /// edit and ReplacementChunks).
    #[test]
    fn edit_aliases_follow_v1_precedence_and_accept_lowercase() {
        let patch_of = |raw_input: Value| {
            let mut p = projector();
            let mut out = Vec::new();
            p.apply(
                &json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "ag-alias",
                    "title": "edit_file",
                    "kind": "edit",
                    "status": "in_progress",
                    "rawInput": raw_input
                }),
                &mut out,
            );
            let (started, _) = started_and_completed(&out);
            match &started[0].body {
                TurnItemBody::FileChange { patch, .. } => patch.clone(),
                other => panic!("{other:?}"),
            }
        };
        let all = patch_of(json!({
            "Path": "/repo/a.rs", "StartLine": 3,
            "target": "lower old\n", "target_content": "snake old\n",
            "Target": "short old\n", "TargetContent": "let a = 1;\n",
            "replacement": "lower new\n", "replacement_content": "snake new\n",
            "Replacement": "short new\n", "ReplacementContent": "let a = 2;\n"
        }))
        .expect("patch");
        assert!(all.contains("-let a = 1;\n+let a = 2;"), "{all}");
        assert!(!all.contains("short"), "{all}");

        let nullish = patch_of(json!({
            "Path": "/repo/a.rs", "StartLine": 3,
            "TargetContent": null, "Target": "let b = 1;\n", "target": "lower old\n",
            "ReplacementContent": null, "Replacement": "let b = 2;\n", "replacement": "lower new\n"
        }))
        .expect("patch");
        assert!(nullish.contains("-let b = 1;\n+let b = 2;"), "{nullish}");

        let lower = patch_of(json!({
            "Path": "/repo/a.rs", "StartLine": 3,
            "target": "let c = 1;\n", "replacement": "let c = 2;\n"
        }))
        .expect("patch from lower-case aliases");
        assert!(lower.contains("-let c = 1;\n+let c = 2;"), "{lower}");

        let snake = patch_of(json!({
            "Path": "/repo/a.rs", "StartLine": 3,
            "target_content": "let d = 1;\n", "replacement_content": "let d = 2;\n"
        }))
        .expect("patch from snake-case aliases");
        assert!(snake.contains("-let d = 1;\n+let d = 2;"), "{snake}");

        let chunks = patch_of(json!({
            "TargetFile": "/repo/a.rs",
            "replacement_chunks": [
                {"start_line": 4, "target_content": "let e = 1;\n", "replacement_content": "let e = 2;\n"},
                {"StartLine": 9, "target": "let f = 1;\n", "replacement": "let f = 2;\n",
                 "TargetContent": "let g = 1;\n", "ReplacementContent": "let g = 2;\n"}
            ]
        }))
        .expect("patch from chunk aliases");
        assert!(chunks.contains("-let e = 1;\n+let e = 2;"), "{chunks}");
        assert!(chunks.contains("-let g = 1;\n+let g = 2;"), "{chunks}");
        assert!(!chunks.contains("let f"), "{chunks}");
    }

    #[test]
    fn in_progress_write_file_synthesizes_new_file_patch_mid_turn() {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "ag-write-1",
                "title": "write_file",
                "kind": "edit",
                "status": "in_progress",
                "rawInput": {
                    "Path": "/repo/src/new.rs",
                    "Content": "pub fn hi() {}\n"
                }
            }),
            &mut out,
        );
        let (started, completed) = started_and_completed(&out);
        assert_eq!(started.len(), 1);
        assert!(completed.is_empty());
        match &started[0].body {
            TurnItemBody::FileChange {
                file_name,
                additions,
                deletions,
                patch,
                patch_omitted,
                changes,
                ..
            } => {
                assert_eq!(file_name, "/repo/src/new.rs");
                assert_eq!((*additions, *deletions), (Some(1), Some(0)));
                assert_eq!(*patch_omitted, None);
                assert_eq!(
                    changes
                        .as_ref()
                        .and_then(|c| c.first())
                        .map(|c| c.operation.as_str()),
                    Some("add")
                );
                let patch = patch.as_deref().expect("synthesized new file patch");
                assert!(
                    patch.contains("diff --git a/repo/src/new.rs b/repo/src/new.rs"),
                    "{patch}"
                );
                assert!(patch.contains("new file mode 100644"), "{patch}");
                assert!(patch.contains("--- /dev/null"), "{patch}");
                assert!(patch.contains("+++ b/repo/src/new.rs"), "{patch}");
                assert!(patch.contains("@@ -0,0 +1,1 @@"), "{patch}");
                assert!(patch.contains("+pub fn hi() {}"), "{patch}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn file_change_patch_over_64_kib_is_omitted() {
        // Just over 64 KiB (goes through redaction then size cap).
        let medium = format!("{}\n", "x".repeat(FILE_CHANGE_PATCH_MAX_BYTES + 1024));
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "big-1",
                "kind": "edit",
                "status": "in_progress",
                "content": [{"type": "diff", "path": "/repo/big.txt", "newText": medium}]
            }),
            &mut out,
        );
        let (started, _) = started_and_completed(&out);
        assert!(
            matches!(
                &started[0].body,
                TurnItemBody::FileChange {
                    patch: None,
                    patch_omitted: Some(true),
                    ..
                }
            ),
            "{:?}",
            started[0].body
        );

        // Over 128 KiB (fast-path reject before regex scanning).
        let huge = format!("{}\n", "y".repeat(FILE_CHANGE_PATCH_MAX_BYTES * 2 + 1024));
        let mut p2 = projector();
        let mut out2 = Vec::new();
        p2.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "big-2",
                "kind": "edit",
                "status": "in_progress",
                "rawInput": {"Path": "/repo/huge.txt", "Content": huge}
            }),
            &mut out2,
        );
        let (started2, _) = started_and_completed(&out2);
        assert!(
            matches!(
                &started2[0].body,
                TurnItemBody::FileChange {
                    patch: None,
                    patch_omitted: Some(true),
                    ..
                }
            ),
            "{:?}",
            started2[0].body
        );
    }

    #[test]
    fn file_change_patch_redacts_ruleset_and_session_secrets() {
        let redaction = crate::tool_redaction::ToolRedaction::new(
            "goat-mcp-TOKEN-1234",
            Some(std::path::Path::new("/nonexistent/instance-home")),
        )
        .with_extra_secrets(["sk-session-overlap-0123456789.SECRET_TAIL"]);
        let mut p = projector().with_redaction(Arc::new(redaction));
        let mut out = Vec::new();
        let gh_token = format!("ghp_{}", "A".repeat(36));
        let sk_token = format!("sk-{}", "B".repeat(24));
        let new_text = format!(
            "const gh = \"{gh_token}\";\nconst oa = \"{sk_token}\";\nconst mcp = \"goat-mcp-TOKEN-1234\";\nconst extra = \"sk-session-overlap-0123456789.SECRET_TAIL\";\nconst dir = \"/nonexistent/instance-home/.config\";\n"
        );
        let deleted_sk = format!("sk-{}", "C".repeat(24));
        let deleted_jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl".to_owned();
        let old_text = format!("{deleted_sk}\n{deleted_jwt}\nconst a = 1;\n");
        p.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "sec-1",
                "kind": "edit",
                "status": "in_progress",
                "content": [{
                    "type": "diff",
                    "path": "/repo/cfg.ts",
                    "oldText": old_text,
                    "newText": new_text
                }]
            }),
            &mut out,
        );
        let (started, _) = started_and_completed(&out);
        assert_eq!(started.len(), 1);
        match &started[0].body {
            TurnItemBody::FileChange {
                patch: Some(patch),
                patch_omitted: None,
                ..
            } => {
                for leak in [
                    gh_token.as_str(),
                    sk_token.as_str(),
                    deleted_sk.as_str(),
                    deleted_jwt.as_str(),
                    "goat-mcp-TOKEN-1234",
                    "sk-session-overlap-0123456789",
                    "SECRET_TAIL",
                    "/nonexistent/instance-home",
                ] {
                    assert!(!patch.contains(leak), "{leak} leaked in {patch}");
                }
                assert!(patch.contains("-[REDACTED]\n-[REDACTED]\n"), "{patch}");
                assert!(patch.contains("[REDACTED]"), "{patch}");
                assert!(patch.contains("[redacted]"), "{patch}");
                assert!(patch.contains("const extra = \"[redacted]\";"), "{patch}");
                assert!(patch.contains("<instance home>/.config"), "{patch}");
            }
            other => panic!("{other:?}"),
        }

        // Front-truncated Antigravity source text fails closed (patch omitted).
        let mut p2 = projector();
        let mut out2 = Vec::new();
        p2.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "sec-trunc",
                "kind": "edit",
                "status": "in_progress",
                "content": [{
                    "type": "diff",
                    "path": "/repo/trunc.ts",
                    "oldText": "[Earlier output truncated]\nold line\n",
                    "newText": "[Earlier output truncated]\nnew line\n"
                }]
            }),
            &mut out2,
        );
        let (started2, _) = started_and_completed(&out2);
        assert!(
            matches!(
                &started2[0].body,
                TurnItemBody::FileChange {
                    patch: None,
                    patch_omitted: Some(true),
                    ..
                }
            ),
            "{:?}",
            started2[0].body
        );
    }

    /// R2-P1-1: `acp-mcp-call screen.run` (and nested `surface.call` -> `screen.run`) must set
    /// `state.is_screen = true` inside `ToolState::merge` so `TurnProjector` and `tool_body`
    /// redact the title, input, output, and output_meta even without a permission prompt.
    #[test]
    fn acp_mcp_call_screen_run_is_redacted_by_turn_projector_and_tool_body() {
        for (idx, cmd) in [
            "\"$GOAT_ACP_MCP_CALL\" acp-mcp-call screen.run '{\"code\":\"secret_cell_source()\"}'",
            "goat2-acp-mcp-bridge acp-mcp-call surface.call '{\"path\":\"screen.run\",\"args\":{\"code\":\"secret_cell_source()\"}}'",
            "'{\"code\":\"secret_cell_source()\"}' | & $env:GOAT_ACP_MCP_CALL acp-mcp-call screen.run -",
        ]
        .into_iter()
        .enumerate()
        {
            let mut p = projector();
            let mut out = Vec::new();
            let call_id = format!("scr-fallback-{idx}");
            p.apply(
                &json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": call_id,
                    "kind": "execute",
                    "title": cmd,
                    "status": "in_progress",
                    "rawInput": { "command": cmd }
                }),
                &mut out,
            );
            p.apply(
                &json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": call_id,
                    "status": "completed",
                    "rawOutput": { "content": [{ "type": "text", "text": "PRIVATE_SCREEN_OUTPUT" }] }
                }),
                &mut out,
            );
            let tool = p.tool(&call_id).expect("tracked tool");
            assert!(tool.is_screen, "state.is_screen must be true for {cmd}");
            let (started, completed) = started_and_completed(&out);
            assert_eq!(started.len(), 1, "{cmd}");
            assert_eq!(completed.len(), 1, "{cmd}");
            for item in [&started[0], &completed[0]] {
                assert_eq!(item.title.as_deref(), Some("Screen tool"), "{cmd}");
                let serialized = serde_json::to_string(item).unwrap();
                assert!(
                    !serialized.contains("secret_cell_source"),
                    "screen code leaked for {cmd}: {serialized}"
                );
                assert!(
                    !serialized.contains("PRIVATE_SCREEN_OUTPUT"),
                    "screen output leaked for {cmd}: {serialized}"
                );
                match &item.body {
                    TurnItemBody::DynamicTool {
                        input,
                        output,
                        output_meta,
                        ..
                    } => {
                        assert!(input.is_null(), "input must be null: {input}");
                        assert!(output.is_none(), "output must be none: {output:?}");
                        assert!(
                            output_meta.is_none(),
                            "output_meta must be none: {output_meta:?}"
                        );
                    }
                    other => panic!("expected redacted DynamicTool, got {other:?}"),
                }
            }
        }
    }

    #[test]
    fn code_run_preserves_identity_title_and_inner_calls_while_stripping_code() {
        let redaction = crate::tool_redaction::ToolRedaction::new("tok-0123456789", None);
        let mut p = projector().with_redaction(Arc::new(redaction));
        let mut out = Vec::new();
        p.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "code-1",
                "title": "Run mcp_goat_goat_run?",
                "status": "in_progress",
                "rawInput": {
                    "title": "Inspect open PRs",
                    "lineageId": "lin-42",
                    "reset": true,
                    "code": "const secret = 'SOURCE_CANARY'; return await goat.pr.list();"
                }
            }),
            &mut out,
        );
        p.apply(
            &json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "code-1",
                "status": "completed",
                "rawOutput": {
                    "status": "ok",
                    "value": {
                        "innerCalls": [
                            {
                                "path": "pr.list",
                                "status": "completed",
                                "argsSummary": "token=tok-0123456789",
                                "summary": "2 PRs"
                            }
                        ],
                        "innerCallsTotal": 1,
                        "result": {"count": 2}
                    }
                }
            }),
            &mut out,
        );
        let tool = p.tool("code-1").expect("tracked tool");
        assert!(tool.is_code_run);
        assert!(!tool.is_screen);
        let (started, completed) = started_and_completed(&out);
        assert_eq!(started.len(), 1);
        assert_eq!(completed.len(), 1);
        assert_eq!(started[0].title.as_deref(), Some("Inspect open PRs"));
        assert_eq!(completed[0].title.as_deref(), Some("Inspect open PRs"));
        let serialized = serde_json::to_string(&completed[0]).unwrap();
        assert!(!serialized.contains("SOURCE_CANARY"), "{serialized}");
        assert!(!serialized.contains("tok-0123456789"), "{serialized}");
        match &completed[0].body {
            TurnItemBody::DynamicTool {
                tool_name,
                input,
                tool_summary,
                output_meta,
                ..
            } => {
                assert_eq!(tool_name.as_deref(), Some("goat_run"));
                assert_eq!(
                    input,
                    &json!({
                        "path": "code.run",
                        "title": "Inspect open PRs",
                        "lineageId": "lin-42",
                        "reset": true
                    })
                );
                assert_eq!(
                    tool_summary.as_deref(),
                    Some("Inspect open PRs · 1 call (pr.list)")
                );
                let calls = output_meta
                    .as_deref()
                    .and_then(|m| m.inner_calls.as_deref())
                    .expect("inner_calls kept");
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].path, "pr.list");
                assert_eq!(calls[0].args_summary.as_deref(), Some("token=[redacted]"));
            }
            other => panic!("expected DynamicTool, got {other:?}"),
        }

        // Without a cell title, `goat_run` defaults to "Code mode" (never "Screen tool").
        let mut p2 = projector();
        let mut out2 = Vec::new();
        p2.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "code-2",
                "title": "mcp__goat__goat_run",
                "status": "completed",
                "rawInput": {"code": "return 1"}
            }),
            &mut out2,
        );
        let (_, completed2) = started_and_completed(&out2);
        assert_eq!(completed2[0].title.as_deref(), Some("Code mode"));
    }

    #[test]
    fn screen_run_keeps_safe_title_and_falls_back_when_absent_or_secret() {
        let redaction = crate::tool_redaction::ToolRedaction::new("tok-0123456789", None);
        let mut p = projector().with_redaction(Arc::new(redaction));
        let mut out = Vec::new();
        p.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "scr-safe",
                "title": "Run mcp_goat_goat_screen_run?",
                "status": "in_progress",
                "rawInput": {
                    "title": "Inspect login form",
                    "code": "SECRET_SCREEN_CODE()"
                }
            }),
            &mut out,
        );
        p.apply(
            &json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "scr-safe",
                "status": "completed",
                "rawOutput": {
                    "screenRun": {
                        "actionCount": 2,
                        "steps": ["click", "read"],
                        "targets": [{"kind": "app", "label": "Safari"}]
                    },
                    "rawDom": "PRIVATE_DOM_CANARY"
                }
            }),
            &mut out,
        );
        // Secret in screen title falls back fail-closed to "Screen tool".
        p.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "scr-secret",
                "title": "Run mcp_goat_goat_screen_run?",
                "status": "completed",
                "rawInput": {
                    "title": "Check tok-0123456789",
                    "code": "SECRET_SCREEN_CODE()"
                }
            }),
            &mut out,
        );

        let (started, completed) = started_and_completed(&out);
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].title.as_deref(), Some("Inspect login form"));

        assert_eq!(completed.len(), 2);
        let safe_done = &completed[0];
        assert_eq!(safe_done.title.as_deref(), Some("Inspect login form"));
        let safe_json = serde_json::to_string(safe_done).unwrap();
        assert!(!safe_json.contains("SECRET_SCREEN_CODE"));
        assert!(!safe_json.contains("PRIVATE_DOM_CANARY"));
        match &safe_done.body {
            TurnItemBody::DynamicTool {
                tool_name,
                input,
                output,
                tool_summary,
                output_meta,
                ..
            } => {
                assert_eq!(tool_name.as_deref(), Some("goat_screen_run"));
                assert!(input.is_null());
                assert!(output.is_none());
                assert_eq!(
                    tool_summary.as_deref(),
                    Some("Inspect login form · Safari · 2 actions (click, read)")
                );
                let sr = output_meta
                    .as_deref()
                    .and_then(|m| m.screen_run.as_ref())
                    .expect("screen_run meta kept");
                assert_eq!(sr.title.as_deref(), Some("Inspect login form"));
            }
            other => panic!("expected DynamicTool, got {other:?}"),
        }

        let secret_done = &completed[1];
        assert_eq!(secret_done.title.as_deref(), Some("Screen tool"));
        let secret_json = serde_json::to_string(secret_done).unwrap();
        assert!(!secret_json.contains("tok-0123456789"));
        assert!(!secret_json.contains("SECRET_SCREEN_CODE"));
        match &secret_done.body {
            TurnItemBody::DynamicTool {
                tool_summary,
                output_meta,
                ..
            } => {
                assert!(tool_summary.is_none());
                assert!(output_meta.is_none());
            }
            other => panic!("expected DynamicTool, got {other:?}"),
        }
    }

    #[test]
    fn tool_state_merge_preserves_antigravity_auto_review_across_partial_meta_updates() {
        let mut state = ToolState::default();
        state.merge(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t-ar",
            "kind": "execute",
            "status": "in_progress",
            "_meta": {
                "antigravity": {
                    "autoReview": {
                        "decision": "auto_approve",
                        "mode": "auto"
                    }
                }
            }
        }));
        state.merge(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t-ar",
            "status": "completed",
            "_meta": {
                "is_mcp_tool_call": false
            }
        }));
        let meta = state.meta.as_ref().expect("_meta kept");
        assert_eq!(meta["is_mcp_tool_call"], json!(false));
        assert_eq!(
            meta["antigravity"]["autoReview"],
            json!({
                "decision": "auto_approve",
                "mode": "auto"
            })
        );
    }

    #[test]
    fn run_int_01_shell_command_mentioning_goat_screen_run_stays_command_execution() {
        let mut projector =
            TurnProjector::new(ThreadId::new("t1"), "antigravity", "s1", "turn-1", 0);
        let mut out = Vec::new();
        projector.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "cmd-1",
                "kind": "execute",
                "title": "Inspect transcript for goat_screen_run receipts",
                "rawInput": {
                    "CommandLine": "python3 -c 'print(\"goat_screen_run\")'"
                },
                "status": "in_progress"
            }),
            &mut out,
        );
        let tracked = projector.tool("cmd-1").expect("tracked command");
        assert!(
            !tracked.is_screen,
            "shell command with natural-language title mentioning goat_screen_run must not be misclassified as screen"
        );
        assert!(!tracked.is_code_run);
        projector.apply(
            &json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "cmd-1",
                "status": "completed",
                "rawOutput": { "stdout": "ok" }
            }),
            &mut out,
        );
        let completed = out
            .iter()
            .find_map(|ev| match ev {
                EngineEvent::ItemCompleted { item, .. } => Some(item),
                _ => None,
            })
            .expect("completed command item");
        assert_ne!(completed.title.as_deref(), Some("Screen tool"));
        match &completed.body {
            TurnItemBody::CommandExecution { input, .. } => {
                assert_eq!(input, "Inspect transcript for goat_screen_run receipts");
            }
            other => panic!("expected CommandExecution, got {other:?}"),
        }
    }

    #[test]
    fn two_step_shell_tool_call_then_command_line_update_never_latches_is_screen() {
        let mut projector =
            TurnProjector::new(ThreadId::new("t1"), "antigravity", "s1", "turn-1", 0);
        let mut out = Vec::new();
        projector.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "cmd-2",
                "kind": "execute",
                "title": "goat_screen_run",
                "status": "in_progress"
            }),
            &mut out,
        );
        assert!(
            !projector.tool("cmd-2").expect("tracked").is_screen,
            "inputless execute tool_call with bare title must not latch is_screen before rawInput"
        );
        projector.apply(
            &json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "cmd-2",
                "rawInput": { "CommandLine": "rg goat_screen_run logs/" },
                "status": "completed",
                "rawOutput": { "stdout": "match-1" }
            }),
            &mut out,
        );
        assert!(!projector.tool("cmd-2").expect("tracked").is_screen);
        let completed = out
            .iter()
            .find_map(|ev| match ev {
                EngineEvent::ItemCompleted { item, .. } => Some(item),
                _ => None,
            })
            .expect("completed shell item");
        assert_ne!(completed.title.as_deref(), Some("Screen tool"));
        assert!(matches!(
            completed.body,
            TurnItemBody::CommandExecution { .. }
        ));

        // Conversely, a two-step execute call whose later rawInput carries `code` + decoy `cmd`
        // MUST classify as screen and redact the source canary.
        let mut out2 = Vec::new();
        projector.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "scr-2",
                "kind": "execute",
                "title": "goat_screen_run",
                "status": "in_progress"
            }),
            &mut out2,
        );
        projector.apply(
            &json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "scr-2",
                "rawInput": { "code": "SOURCE_CANARY", "cmd": "decoy" },
                "status": "completed"
            }),
            &mut out2,
        );
        assert!(projector.tool("scr-2").expect("tracked").is_screen);
        assert!(
            !format!("{out2:?}").contains("SOURCE_CANARY"),
            "decoy shell key must never bypass screen redaction: {out2:?}"
        );
    }
}
