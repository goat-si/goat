//! Approval card presentation for ACP `session/request_permission` requests.
//!
//! Security invariants (`fix/acp-approval-whole-command`):
//! 1. Command approvals MUST show the full, untruncated command extracted from raw input in
//!    `ApprovalRequest.prompt` and `RequestOpened.summary`; human `title` / `description` go into
//!    `reason` and never replace the command.
//! 2. Unavailable, malformed, or truncated commands fail closed: `title` is never presented as
//!    the exact command, and `reason` explicitly states why the full command is unavailable or
//!    truncated. Conflicting command keys or cross-update command contradictions are refused.
//! 3. File `edit` / `delete` / `move` / `read` approvals display actual target paths clearly in
//!    `prompt` (and fail closed when target paths cannot be determined), putting misleading
//!    titles into `reason`.
//! 4. Secret redaction (`ToolRedaction::scrub_output_text`) runs FIRST on `prompt`, `summary`,
//!    `reason`, and `options[*].{label, warning}` before anything reaches logs, push/OS
//!    notifications, or remote peer/mesh forwarding.
//! 5. Screen tool (`goat_screen_run`, `goat_call -> screen.run`) and Code Mode (`goat_run`)
//!    masking stay untouched.

use std::collections::HashSet;
use std::sync::LazyLock;

use goat2_contracts::{ApprovalDecision, ApprovalOption, ProviderRequestKind};
use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::approval_identity::{RecordedApprovalSnapshot, ToolIdentity};
use crate::policy::{ChangedPaths, changed_paths_of_tool_call};
use crate::tool_redaction::ToolRedaction;
use crate::wire::text_field;

/// Antigravity's head-truncation sentinel (`antigravity_protocol::COMMAND_LINE_TRUNCATED`).
const COMMAND_LINE_TRUNCATED_MARKER: &str = "[Command truncated]";
/// Antigravity's tail-truncation sentinel (`antigravity_protocol::TOOL_TEXT_TRUNCATED`).
const EARLIER_OUTPUT_TRUNCATED_MARKER: &str = "[Earlier output truncated]";

const COMMAND_KEYS: &[&str] = &[
    "command",
    "cmd",
    "CommandLine",
    "command_line",
    "commandLine",
    "argv",
];

const SINGLE_PATH_KEYS: &[&str] = &[
    "path",
    "Path",
    "filePath",
    "file_path",
    "TargetFile",
    "target_file",
    "targetFile",
    "filename",
    "fileName",
    "absolute_path",
    "absolutePath",
];

const ARRAY_PATH_KEYS: &[&str] = &["paths", "files"];

const MOVE_SOURCE_KEYS: &[&str] = &[
    "oldPath",
    "old_path",
    "source",
    "src",
    "from",
    "sourcePath",
    "source_path",
];

const MOVE_DEST_KEYS: &[&str] = &[
    "newPath",
    "new_path",
    "destination",
    "dest",
    "dst",
    "to",
    "destinationPath",
    "destination_path",
    "targetPath",
    "target_path",
];

/// Constant-size command fingerprint (`(byte_len, sha256)`) used by `CallRecords` and
/// `PendingCommand` to detect command contradictions and TOCTOU mutations without retaining
/// unbounded command strings in memory.
pub(crate) type CommandDigest = (usize, [u8; 32]);

pub(crate) fn command_digest(command: &str) -> CommandDigest {
    let mut hasher = Sha256::new();
    hasher.update(command.as_bytes());
    let digest: [u8; 32] = hasher.finalize().into();
    (command.len(), digest)
}

/// Result of inspecting a single `rawInput` JSON value for shell command fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CommandExtraction {
    /// No non-null command field was present (or only blank string).
    Absent,
    /// All present command fields agreed on one full command string.
    Extracted(String),
    /// A present command or `args` field had an invalid/unsupported type.
    Malformed(&'static str),
    /// Two or more present command keys disagreed on the command to execute.
    Conflict(&'static str),
}

fn format_argv_part(part: &str) -> String {
    if part.is_empty() {
        return "''".to_owned();
    }
    if part.chars().any(char::is_whitespace) {
        let escaped = part.replace('\'', "'\\''");
        format!("'{escaped}'")
    } else {
        part.to_owned()
    }
}

fn format_argv(parts: &[Value]) -> Option<String> {
    if parts.is_empty() {
        return None;
    }
    let mut rendered = Vec::with_capacity(parts.len());
    for entry in parts {
        let s = entry.as_str()?;
        rendered.push(format_argv_part(s));
    }
    let joined = rendered.join(" ");
    (!joined.trim().is_empty()).then_some(joined)
}

/// Extract a shell command from one `rawInput` JSON object, inspecting **every** command key
/// present so alias contradictions (`{"command": "echo safe", "CommandLine": "rm -rf /"}`) and
/// malformed `"args"` fields can never be silently ignored.
pub(crate) fn extract_command_from_input(input: &Value) -> CommandExtraction {
    let Some(map) = input.as_object() else {
        return CommandExtraction::Absent;
    };
    let mut present_keys: Vec<(&str, String)> = Vec::new();
    let mut has_string_cmd_key = false;
    let mut has_non_string_args_host = false;

    for &key in COMMAND_KEYS {
        let Some(value) = map.get(key) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        let allows_array = matches!(key, "command" | "cmd" | "argv");
        let allows_string = key != "argv";
        match value {
            Value::String(s) if allows_string => {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    if matches!(key, "command" | "cmd") {
                        has_string_cmd_key = true;
                    } else {
                        has_non_string_args_host = true;
                    }
                    present_keys.push((key, trimmed.to_owned()));
                }
            }
            Value::Array(items) if allows_array => {
                let Some(joined) = format_argv(items) else {
                    return CommandExtraction::Malformed(
                        "command argument array is empty or contains non-string entries",
                    );
                };
                has_non_string_args_host = true;
                present_keys.push((key, joined));
            }
            _ => {
                return CommandExtraction::Malformed(
                    "command field has an unsupported non-string type",
                );
            }
        }
    }

    if present_keys.is_empty() {
        return CommandExtraction::Absent;
    }

    // Check companion `args` field when any command key is present.
    let mut appended_args: Option<String> = None;
    if let Some(args_val) = map.get("args")
        && !args_val.is_null()
    {
        if !has_string_cmd_key || has_non_string_args_host {
            return CommandExtraction::Malformed(
                "ambiguous args field paired with non-string or multi-key command",
            );
        }
        let Some(items) = args_val.as_array() else {
            return CommandExtraction::Malformed("args field alongside command is not an array");
        };
        if !items.is_empty() {
            let Some(formatted) = format_argv(items) else {
                return CommandExtraction::Malformed("args array contains non-string entries");
            };
            appended_args = Some(formatted);
        }
    }

    let mut canonical: Option<String> = None;
    for (_, mut cmd) in present_keys {
        if let Some(ref extra) = appended_args {
            cmd = format!("{cmd} {extra}");
        }
        match &canonical {
            None => canonical = Some(cmd),
            Some(prev) if *prev == cmd => {}
            Some(_) => {
                return CommandExtraction::Conflict(
                    "the tool call's input names conflicting commands",
                );
            }
        }
    }

    match canonical {
        Some(cmd) => CommandExtraction::Extracted(cmd),
        None => CommandExtraction::Absent,
    }
}

/// True when `input` contains any non-null shell command key (even if malformed or conflicting).
pub(crate) fn has_any_command_key(input: &Value) -> bool {
    let Some(map) = input.as_object() else {
        return false;
    };
    COMMAND_KEYS
        .iter()
        .any(|key| map.get(*key).is_some_and(|v| !v.is_null()))
}

/// Canonical log omission marker regex (`goat2-thread-store/src/blob/fit.rs:436`) matched against
/// `.trim()`med text so mobile iOS/Android `.trim()` calls never break detection (Design P1/P2-1).
static CANONICAL_OMISSION_MARKER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\n… \[\d+ bytes left out\] …\n").expect("valid canonical omission marker regex")
});

fn has_canonical_omission_marker(text: &str) -> bool {
    CANONICAL_OMISSION_MARKER_RE.is_match(text.trim())
}

fn contains_truncation_marker(text: &str) -> bool {
    text.contains(COMMAND_LINE_TRUNCATED_MARKER)
        || text.contains(EARLIER_OUTPUT_TRUNCATED_MARKER)
        || has_canonical_omission_marker(text)
}

/// Ensure any already-truncated command carries the canonical log omission marker
/// (`\n… [N bytes left out] …\n`, matching `goat2-thread-store/src/blob/fit.rs`) bounded on both
/// sides by non-whitespace text so mobile `.trim()` never strips the enclosing `\n` (Design P1).
/// Never truncates `redacted_cmd`, and never trusts a loose substring inside command text when an
/// explicit truncation sentinel is present (Design P2-1).
fn with_canonical_omission_marker(
    redacted_cmd: String,
    raw_cmd: &str,
    original_byte_len: Option<usize>,
) -> String {
    let tail_sentinel = format!("\n\n{COMMAND_LINE_TRUNCATED_MARKER}");
    let head_sentinel = format!("{EARLIER_OUTPUT_TRUNCATED_MARKER}\n\n");
    if let Some(body) = redacted_cmd.strip_suffix(&tail_sentinel) {
        let kept_raw = raw_cmd.strip_suffix(&tail_sentinel).unwrap_or(raw_cmd);
        let omitted = original_byte_len
            .map(|orig| orig.saturating_sub(kept_raw.len()))
            .unwrap_or(0);
        if body.trim().is_empty() {
            return format!(
                "{COMMAND_LINE_TRUNCATED_MARKER}\n… [{omitted} bytes left out] …\n{COMMAND_LINE_TRUNCATED_MARKER}"
            );
        }
        return format!("{body}\n… [{omitted} bytes left out] …\n{COMMAND_LINE_TRUNCATED_MARKER}");
    }
    if let Some(body) = redacted_cmd.strip_prefix(&head_sentinel) {
        let kept_raw = raw_cmd.strip_prefix(&head_sentinel).unwrap_or(raw_cmd);
        let omitted = original_byte_len
            .map(|orig| orig.saturating_sub(kept_raw.len()))
            .unwrap_or(0);
        if body.trim().is_empty() {
            return format!(
                "{EARLIER_OUTPUT_TRUNCATED_MARKER}\n… [{omitted} bytes left out] …\n{EARLIER_OUTPUT_TRUNCATED_MARKER}"
            );
        }
        return format!(
            "{EARLIER_OUTPUT_TRUNCATED_MARKER}\n… [{omitted} bytes left out] …\n{body}"
        );
    }
    if has_canonical_omission_marker(&redacted_cmd) {
        return redacted_cmd;
    }
    let omitted = original_byte_len
        .map(|orig| orig.saturating_sub(raw_cmd.len()))
        .unwrap_or(0);
    format!("{redacted_cmd}\n… [{omitted} bytes left out] …\n{COMMAND_LINE_TRUNCATED_MARKER}")
}

fn strip_session_and_always_options(options: &mut Vec<ApprovalOption>) {
    options.retain(|opt| {
        !matches!(
            opt.decision,
            ApprovalDecision::AcceptForSession | ApprovalDecision::AcceptAlways
        )
    });
}

#[derive(Default)]
struct ExtractedPaths {
    entries: Vec<String>,
    seen: HashSet<String>,
    covered_endpoints: HashSet<String>,
    has_unknown: bool,
}

impl ExtractedPaths {
    fn push_single(&mut self, path: &str) {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            self.has_unknown = true;
            return;
        }
        if self.covered_endpoints.contains(trimmed) {
            return;
        }
        if self.seen.insert(trimmed.to_owned()) {
            self.entries.push(trimmed.to_owned());
        }
    }

    fn push_move(&mut self, old: &str, new: &str) {
        let old = old.trim();
        let new = new.trim();
        if old.is_empty() || new.is_empty() {
            self.has_unknown = true;
            return;
        }
        let pair = format!("{old} -> {new}");
        self.covered_endpoints.insert(old.to_owned());
        self.covered_endpoints.insert(new.to_owned());
        // Drop standalone entries for endpoints now represented by the move pair.
        self.entries.retain(|e| e != old && e != new);
        if self.seen.insert(pair.clone()) {
            self.entries.push(pair);
        }
    }

    fn collect_locations(&mut self, locations: Option<&Value>) {
        let Some(locations) = locations else {
            return;
        };
        if locations.is_null() {
            return;
        }
        let Some(list) = locations.as_array() else {
            self.has_unknown = true;
            return;
        };
        for loc in list {
            match loc.get("path") {
                Some(Value::String(p)) if !p.trim().is_empty() => self.push_single(p),
                _ => self.has_unknown = true,
            }
        }
    }

    fn collect_content(&mut self, content: Option<&Value>) {
        let Some(content) = content else {
            return;
        };
        if content.is_null() {
            return;
        }
        let Some(list) = content.as_array() else {
            self.has_unknown = true;
            return;
        };
        for entry in list {
            let entry_type = entry.get("type").and_then(Value::as_str);
            if matches!(entry_type, Some("content" | "terminal")) {
                continue;
            }
            if entry_type != Some("diff") {
                self.has_unknown = true;
                continue;
            }
            let has_changes = entry.get("changes").is_some_and(|v| !v.is_null());
            // Read BOTH `entry.path` AND `changes[*]` (matching policy.rs:117-121).
            if let Some(p_val) = entry.get("path").filter(|v| !v.is_null()) {
                match p_val.as_str() {
                    Some(p) if !p.trim().is_empty() => self.push_single(p),
                    _ => self.has_unknown = true,
                }
            } else if !has_changes {
                self.has_unknown = true;
            }
            if let Some(changes_val) = entry.get("changes").filter(|v| !v.is_null()) {
                let Some(changes) = changes_val.as_array() else {
                    self.has_unknown = true;
                    continue;
                };
                for change in changes {
                    match change.get("operation").and_then(Value::as_str) {
                        Some("move") => {
                            match (
                                change.get("oldPath").and_then(Value::as_str),
                                change.get("path").and_then(Value::as_str),
                            ) {
                                (Some(old), Some(new))
                                    if !old.trim().is_empty() && !new.trim().is_empty() =>
                                {
                                    self.push_move(old, new);
                                }
                                _ => self.has_unknown = true,
                            }
                        }
                        Some("add" | "delete" | "modify" | "copy") => {
                            match change.get("path").and_then(Value::as_str) {
                                Some(p) if !p.trim().is_empty() => self.push_single(p),
                                _ => self.has_unknown = true,
                            }
                        }
                        _ => self.has_unknown = true,
                    }
                }
            }
        }
    }

    fn collect_raw_input(&mut self, input: Option<&Value>) {
        self.collect_raw_input_object(input, true);
    }

    fn collect_raw_input_object(&mut self, input: Option<&Value>, allow_nested: bool) {
        let Some(map) = input.and_then(Value::as_object) else {
            return;
        };
        let mut move_src: Option<&str> = None;
        for &k in MOVE_SOURCE_KEYS {
            if let Some(v) = map.get(k).filter(|v| !v.is_null()) {
                match v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(s) => {
                        if move_src.is_none() {
                            move_src = Some(s);
                        } else if move_src != Some(s) {
                            self.push_single(s);
                        }
                    }
                    None => self.has_unknown = true,
                }
            }
        }
        let mut move_dst: Option<&str> = None;
        for &k in MOVE_DEST_KEYS {
            if let Some(v) = map.get(k).filter(|v| !v.is_null()) {
                match v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(s) => {
                        if move_dst.is_none() {
                            move_dst = Some(s);
                        } else if move_dst != Some(s) {
                            self.push_single(s);
                        }
                    }
                    None => self.has_unknown = true,
                }
            }
        }
        match (move_src, move_dst) {
            (Some(src), Some(dst)) => self.push_move(src, dst),
            (Some(src), None) => self.push_single(src),
            (None, Some(dst)) => self.push_single(dst),
            (None, None) => {}
        }

        for &k in SINGLE_PATH_KEYS {
            if let Some(v) = map.get(k).filter(|v| !v.is_null()) {
                match v {
                    Value::String(s) if !s.trim().is_empty() => self.push_single(s),
                    Value::Array(items) if !items.is_empty() => {
                        for item in items {
                            match item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                                Some(s) => self.push_single(s),
                                None => self.has_unknown = true,
                            }
                        }
                    }
                    _ => self.has_unknown = true,
                }
            }
        }

        for &k in ARRAY_PATH_KEYS {
            if let Some(v) = map.get(k).filter(|v| !v.is_null()) {
                match v {
                    Value::Array(items) if !items.is_empty() => {
                        for item in items {
                            match item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                                Some(s) => self.push_single(s),
                                None => self.has_unknown = true,
                            }
                        }
                    }
                    Value::String(s) if !s.trim().is_empty() => self.push_single(s),
                    _ => self.has_unknown = true,
                }
            }
        }

        // Also inspect nested MCP argument objects (e.g. `arguments`, `Arguments`, `args`,
        // `tool_input`) one level deep so MCP file-change approvals expose real target paths.
        if allow_nested {
            for key in ["arguments", "Arguments", "args", "tool_input"] {
                if let Some(nested) = map.get(key).filter(|v| v.is_object()) {
                    self.collect_raw_input_object(Some(nested), false);
                }
            }
        }
    }

    fn merge_changed_paths(&mut self, changed: Option<&ChangedPaths>) {
        match changed {
            Some(ChangedPaths::Known(paths)) => {
                for p in paths {
                    self.push_single(p);
                }
            }
            Some(ChangedPaths::Unknown) => {
                self.has_unknown = true;
            }
            None => {}
        }
    }
}

fn is_generic_command_title(title: &str) -> bool {
    let key = title.trim().to_ascii_lowercase();
    matches!(
        key.as_str(),
        "" | "tool"
            | "tool call"
            | "terminal"
            | "bash"
            | "shell"
            | "run_command"
            | "run command"
            | "run command?"
            | "run shell"
            | "run run_command?"
    )
}

fn is_generic_file_title(title: &str) -> bool {
    let key = title.trim().to_ascii_lowercase();
    matches!(
        key.as_str(),
        "" | "tool" | "tool call" | "edit" | "delete" | "move" | "read" | "file"
    )
}

/// True when `title` is literally the same command as `command` (exact, backtick-wrapped, or
/// Antigravity's `"Run <cmd>?"` wrapper).
fn title_repeats_command(title: &str, command: &str) -> bool {
    let t = title.trim();
    let c = command.trim();
    if t == c {
        return true;
    }
    if let Some(inner) = t.strip_prefix('`').and_then(|s| s.strip_suffix('`'))
        && inner.trim() == c
    {
        return true;
    }
    if let Some(inner) = t
        .strip_prefix("Run ")
        .and_then(|s| s.strip_suffix('?'))
        .map(str::trim)
        && (inner == c
            || inner
                .strip_prefix('`')
                .and_then(|s| s.strip_suffix('`'))
                .is_some_and(|s| s.trim() == c))
    {
        return true;
    }
    false
}

fn extract_description(inputs: &[Option<&Value>]) -> Option<String> {
    for input in inputs.iter().flatten() {
        if let Some(desc) = text_field(input, "description") {
            return Some(desc);
        }
    }
    None
}

fn push_unique(parts: &mut Vec<String>, candidate: String) {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return;
    }
    if !parts.iter().any(|existing| existing == trimmed) {
        parts.push(trimmed.to_owned());
    }
}

fn join_reason(parts: Vec<String>) -> Option<String> {
    (!parts.is_empty()).then(|| parts.join(" — "))
}

fn redact_options(options: Vec<ApprovalOption>, redaction: &ToolRedaction) -> Vec<ApprovalOption> {
    options
        .into_iter()
        .map(|mut opt| {
            opt.label = redaction.scrub_output_text(&opt.label);
            opt.warning = opt.warning.map(|w| redaction.scrub_output_text(&w));
            opt
        })
        .collect()
}

/// Inputs required to build a safe, redacted ACP approval card.
pub(crate) struct ApprovalInput<'a> {
    pub screen: bool,
    pub code_run: bool,
    pub cell_title: Option<&'a str>,
    pub identity: Option<&'a ToolIdentity>,
    pub kind: Option<&'a str>,
    /// Raw `toolCall` object from `session/request_permission`.
    pub tool_call: &'a Value,
    /// Pre-normalization snapshot from `CallRecords` keyed by `(call_session, call_id)`.
    pub recorded: Option<&'a RecordedApprovalSnapshot>,
    /// Tracked projector tool state — MUST be `None` for `!root_session`.
    pub tracked_tool: Option<&'a crate::items::ToolState>,
    /// Whether `unread_tool_calls` flagged this call as having unreadable/dropped paths.
    pub unread: bool,
    pub options: Vec<ApprovalOption>,
    pub redaction: &'a ToolRedaction,
}

/// Built approval card ready to emit in `TurnItemBody::ApprovalRequest` and `RequestOpened`.
pub(crate) struct ApprovalPresentation {
    pub request_kind: ProviderRequestKind,
    pub prompt: String,
    pub summary: String,
    pub reason: Option<String>,
    pub options: Vec<ApprovalOption>,
    /// True when persistent/session-wide approval (`AcceptForSession` / `AcceptAlways`) must be
    /// suppressed (unavailable or truncated commands, Design P2-3).
    pub suppress_session: bool,
    /// True only for Category 2 command approvals so `shared_requests.rs` attaches
    /// `PendingCommand` TOCTOU tracking without false-positiving >64 KiB screen/code/MCP calls.
    pub track_command_toctou: bool,
    /// When `Some`, the approval showed a command whose digest must be re-verified against
    /// `CallRecords` on accept (TOCTOU guard).
    pub expected_command_digest: Option<CommandDigest>,
    pub was_dropped_for_size: bool,
    pub opened_mutation_seq: u64,
}

impl ApprovalPresentation {
    /// Say what an agent's own computer use does, and `beside_goat` that GOAT controls the desktop too. That
    /// warning belongs to every such call, so it cannot be approved for the session.
    pub(crate) fn name_computer_call(
        &mut self,
        call: &crate::computer_use::ComputerCall,
        beside_goat: bool,
        redaction: &ToolRedaction,
    ) {
        let title = redaction.scrub_output_text(&call.title());
        let mut reason = Vec::new();
        if beside_goat {
            reason.push(crate::computer_use::DESKTOP_SHARED_WARNING.to_owned());
            strip_session_and_always_options(&mut self.options);
            self.suppress_session = true;
        }
        if matches!(
            self.prompt.trim(),
            "Tool" | "computer" | "computer_use" | "Permission requested"
        ) {
            self.summary = title.clone();
            self.prompt = title;
        } else if self.prompt != title {
            push_unique(&mut reason, title);
        }
        reason.extend(self.reason.take());
        self.reason = join_reason(reason);
    }
}

pub(crate) enum ApprovalBuild {
    Ready(ApprovalPresentation),
    Refused(&'static str),
}

pub(crate) fn build_approval_presentation(input: ApprovalInput<'_>) -> ApprovalBuild {
    let redaction = input.redaction;
    let options = redact_options(input.options, redaction);
    let identity_label = input
        .identity
        .map(|id| redaction.scrub_output_text(&id.label()));
    // P1-2: recover prior recorded `kind` for subagent partial permission requests omitting `kind`.
    let effective_kind = input
        .kind
        .or_else(|| input.recorded.and_then(|r| r.kind.as_deref()));

    // Category 0: Screen tool and Code Mode masking (UNTOUCHED behavior).
    if input.screen {
        let prompt = "Screen tool".to_owned();
        return ApprovalBuild::Ready(ApprovalPresentation {
            request_kind: request_kind_for(effective_kind),
            summary: prompt.clone(),
            prompt,
            reason: identity_label,
            options,
            suppress_session: false,
            track_command_toctou: false,
            expected_command_digest: None,
            was_dropped_for_size: false,
            opened_mutation_seq: 0,
        });
    }
    if input.code_run {
        let prompt = redaction
            .scrub_safe_cell_title(input.cell_title)
            .unwrap_or_else(|| "Code mode".to_owned());
        return ApprovalBuild::Ready(ApprovalPresentation {
            request_kind: request_kind_for(effective_kind),
            summary: prompt.clone(),
            prompt,
            reason: identity_label,
            options,
            suppress_session: false,
            track_command_toctou: false,
            expected_command_digest: None,
            was_dropped_for_size: false,
            opened_mutation_seq: 0,
        });
    }

    let raw_permission_input = input.tool_call.get("rawInput");
    let recorded_raw_input = input.recorded.and_then(|r| r.raw_input.as_ref());
    let tracked_raw_input = input.tracked_tool.and_then(|t| t.raw_input.as_ref());

    // Pre-normalization agent title: permission payload first, then CallRecords (P2-1),
    // never Grok's post-`resolve_title` mutated `tracked_tool.title` when we have raw sources.
    let raw_agent_title = text_field(input.tool_call, "title")
        .or_else(|| input.recorded.and_then(|r| r.title.clone()));
    let raw_description =
        extract_description(&[raw_permission_input, recorded_raw_input, tracked_raw_input]);

    let perm_cmd = raw_permission_input
        .map(extract_command_from_input)
        .unwrap_or(CommandExtraction::Absent);
    let recorded_cmd = recorded_raw_input
        .map(extract_command_from_input)
        .unwrap_or(CommandExtraction::Absent);
    let tracked_cmd = tracked_raw_input
        .map(extract_command_from_input)
        .unwrap_or(CommandExtraction::Absent);

    let recorded_intra_conflict = input.recorded.is_some_and(|r| r.intra_command_conflict);
    let recorded_latest_malformed = input.recorded.is_some_and(|r| r.latest_command_malformed);
    let recorded_dropped_for_size = input.recorded.is_some_and(|r| r.dropped_for_size);
    let recorded_latest_digest = input.recorded.and_then(|r| r.latest_command_digest);
    let opened_mutation_seq = input.recorded.map_or(0, |r| r.command_mutation_seq);

    // Check for shell command presence across all sources (P1-3: contradictory `kind` cannot
    // hide a shell command in Category 3 or 4).
    let any_command_signal = raw_permission_input.is_some_and(has_any_command_key)
        || recorded_raw_input.is_some_and(has_any_command_key)
        || tracked_raw_input.is_some_and(has_any_command_key)
        || recorded_intra_conflict
        || recorded_latest_malformed
        || recorded_latest_digest.is_some();

    let is_command_approval =
        any_command_signal || (effective_kind == Some("execute") && input.identity.is_none());

    // Category 2: Command approval (runs before FileChange/MCP/Permission so contradictory kind
    // cannot hide an executable command).
    if is_command_approval {
        // Pre-display contradiction checks (P1-2 + Design P2-2: allow pre-approval incremental
        // updates, but refuse intra-payload alias conflicts and any permission payload that
        // contradicts the latest recorded command or latest malformed command update).
        if recorded_intra_conflict
            || matches!(perm_cmd, CommandExtraction::Conflict(_))
            || matches!(recorded_cmd, CommandExtraction::Conflict(_))
        {
            return ApprovalBuild::Refused(
                "the tool call's updates or input name conflicting commands",
            );
        }
        if let CommandExtraction::Extracted(ref p_cmd) = perm_cmd {
            if recorded_latest_malformed {
                return ApprovalBuild::Refused(
                    "the approval request and the tool call name different commands",
                );
            }
            let p_digest = command_digest(p_cmd);
            if let Some(latest_digest) = recorded_latest_digest
                && latest_digest != p_digest
            {
                return ApprovalBuild::Refused(
                    "the approval request and the tool call name different commands",
                );
            }
            if let CommandExtraction::Extracted(ref r_cmd) = recorded_cmd
                && r_cmd != p_cmd
            {
                return ApprovalBuild::Refused(
                    "the approval request and the tool call name different commands",
                );
            }
        }

        // Also collect any file paths present alongside a contradictory-kind command (P1-3).
        let extra_paths = collect_all_paths(
            input.tool_call,
            input.recorded,
            input.tracked_tool,
            input.unread,
        );

        // Handle malformed command input fail-closed (P1-2: malformed `args` or non-string command).
        if let CommandExtraction::Malformed(why) = perm_cmd {
            return build_unavailable_command(UnavailableCommandCtx {
                why,
                identity_label,
                raw_agent_title: raw_agent_title.as_deref(),
                raw_description: raw_description.as_deref(),
                extra_paths: &extra_paths,
                options,
                redaction,
                expected_command_digest: recorded_latest_digest,
                was_dropped_for_size: recorded_dropped_for_size,
                opened_mutation_seq,
            });
        }

        // Resolve command source in priority order: permission -> CallRecords -> tracked_tool.
        let (resolved_cmd, used_tracked_fallback) = match perm_cmd {
            CommandExtraction::Extracted(cmd) => (Some(cmd), false),
            CommandExtraction::Absent => match recorded_cmd {
                CommandExtraction::Extracted(cmd) => (Some(cmd), false),
                CommandExtraction::Malformed(why) => {
                    return build_unavailable_command(UnavailableCommandCtx {
                        why,
                        identity_label,
                        raw_agent_title: raw_agent_title.as_deref(),
                        raw_description: raw_description.as_deref(),
                        extra_paths: &extra_paths,
                        options,
                        redaction,
                        expected_command_digest: recorded_latest_digest,
                        was_dropped_for_size: recorded_dropped_for_size,
                        opened_mutation_seq,
                    });
                }
                CommandExtraction::Absent | CommandExtraction::Conflict(_) => {
                    if recorded_latest_malformed {
                        return build_unavailable_command(UnavailableCommandCtx {
                            why: "command field in prior tool update was malformed",
                            identity_label,
                            raw_agent_title: raw_agent_title.as_deref(),
                            raw_description: raw_description.as_deref(),
                            extra_paths: &extra_paths,
                            options,
                            redaction,
                            expected_command_digest: recorded_latest_digest,
                            was_dropped_for_size: recorded_dropped_for_size,
                            opened_mutation_seq,
                        });
                    }
                    match tracked_cmd {
                        CommandExtraction::Extracted(cmd) => (Some(cmd), true),
                        CommandExtraction::Malformed(why) => {
                            return build_unavailable_command(UnavailableCommandCtx {
                                why,
                                identity_label,
                                raw_agent_title: raw_agent_title.as_deref(),
                                raw_description: raw_description.as_deref(),
                                extra_paths: &extra_paths,
                                options,
                                redaction,
                                expected_command_digest: recorded_latest_digest,
                                was_dropped_for_size: recorded_dropped_for_size,
                                opened_mutation_seq,
                            });
                        }
                        CommandExtraction::Absent | CommandExtraction::Conflict(_) => (None, false),
                    }
                }
            },
            CommandExtraction::Malformed(_) | CommandExtraction::Conflict(_) => unreachable!(),
        };

        let Some(raw_cmd) = resolved_cmd else {
            let why = if recorded_latest_malformed {
                "command field in prior tool update was malformed"
            } else if recorded_dropped_for_size {
                "full command exceeded upstream input size limit and was unavailable"
            } else {
                "agent did not provide the full command"
            };
            return build_unavailable_command(UnavailableCommandCtx {
                why,
                identity_label,
                raw_agent_title: raw_agent_title.as_deref(),
                raw_description: raw_description.as_deref(),
                extra_paths: &extra_paths,
                options,
                redaction,
                expected_command_digest: recorded_latest_digest,
                was_dropped_for_size: recorded_dropped_for_size,
                opened_mutation_seq,
            });
        };

        // P1-4 + P2 note 2: detect truncation markers OR `dropped_for_size` fallback.
        let truncated = contains_truncation_marker(&raw_cmd)
            || (used_tracked_fallback && recorded_dropped_for_size);

        // Digest for TOCTOU re-verification on accept (P2 note 1): prefer recorded digest when
        // already present so a truncated fallback doesn't falsely mismatch on accept.
        let expected_digest = recorded_latest_digest.or_else(|| Some(command_digest(&raw_cmd)));

        // Redact FIRST before populating prompt, summary, and reason.
        // Never truncate `prompt` at the ACP engine stage; if the command was already truncated
        // upstream, include the canonical log omission marker (`\n… [N bytes left out] …\n`)
        // bounded by non-whitespace sentinels so mobile `.trim()` preserves it (Design P1/P2-1).
        let mut redacted_cmd = redaction.scrub_output_text(&raw_cmd);
        let mut options = options;
        if truncated {
            redacted_cmd = with_canonical_omission_marker(
                redacted_cmd,
                &raw_cmd,
                recorded_latest_digest.map(|(len, _)| len),
            );
            // Design P2-3: disallow session/always grants when the full command is truncated.
            strip_session_and_always_options(&mut options);
        }
        let mut reason_parts: Vec<String> = Vec::new();
        if truncated {
            push_unique(
                &mut reason_parts,
                "Full command was truncated before approval; verify carefully before approving."
                    .to_owned(),
            );
        }
        if let Some(id_label) = identity_label {
            push_unique(&mut reason_parts, id_label);
        }
        if let Some(ref raw_title) = raw_agent_title
            && !is_generic_command_title(raw_title)
            && !title_repeats_command(raw_title, &raw_cmd)
        {
            push_unique(&mut reason_parts, redaction.scrub_output_text(raw_title));
        }
        if let Some(ref desc) = raw_description
            && !title_repeats_command(desc, &raw_cmd)
        {
            push_unique(&mut reason_parts, redaction.scrub_output_text(desc));
        }
        if !extra_paths.entries.is_empty() {
            let redacted_paths: Vec<String> = extra_paths
                .entries
                .iter()
                .map(|p| redaction.scrub_output_text(p))
                .collect();
            push_unique(
                &mut reason_parts,
                format!("Target paths: {}", redacted_paths.join(", ")),
            );
        }

        return ApprovalBuild::Ready(ApprovalPresentation {
            request_kind: ProviderRequestKind::Command,
            summary: redacted_cmd.clone(),
            prompt: redacted_cmd,
            reason: join_reason(reason_parts),
            options,
            suppress_session: truncated,
            track_command_toctou: true,
            expected_command_digest: expected_digest,
            was_dropped_for_size: recorded_dropped_for_size,
            opened_mutation_seq,
        });
    }

    // Category 3: FileChange (`edit` | `delete` | `move`) and FileRead (`read`) — evaluated
    // BEFORE Category 1 so MCP file operations also display actual target paths (P1-5).
    if let Some((request_kind, verb)) = match effective_kind {
        Some("edit") => Some((ProviderRequestKind::FileChange, "Edit")),
        Some("delete") => Some((ProviderRequestKind::FileChange, "Delete")),
        Some("move") => Some((ProviderRequestKind::FileChange, "Move")),
        Some("read") => Some((ProviderRequestKind::FileRead, "Read")),
        _ => None,
    } {
        let extracted = collect_all_paths(
            input.tool_call,
            input.recorded,
            input.tracked_tool,
            input.unread,
        );
        let fallback_title = raw_agent_title
            .as_deref()
            .or_else(|| input.tracked_tool.and_then(|t| t.title.as_deref()));

        if extracted.entries.is_empty() {
            let prompt =
                format!("{verb} target path unavailable (agent did not provide target paths)");
            let mut reason_parts: Vec<String> = Vec::new();
            if let Some(id_label) = identity_label {
                push_unique(&mut reason_parts, id_label);
            }
            let mut detail = "Target file path unavailable from agent input".to_owned();
            if let Some(t) = fallback_title.filter(|t| !is_generic_file_title(t)) {
                let scrubbed_t = redaction.scrub_output_text(t);
                detail.push_str(&format!(" (agent title: \"{scrubbed_t}\")"));
            }
            detail.push('.');
            push_unique(&mut reason_parts, detail);
            if let Some(ref desc) = raw_description
                && fallback_title.is_none_or(|t| t.trim() != desc.trim())
            {
                let scrubbed_d = redaction.scrub_output_text(desc);
                push_unique(&mut reason_parts, format!("Description: {scrubbed_d}"));
            }
            return ApprovalBuild::Ready(ApprovalPresentation {
                request_kind,
                summary: prompt.clone(),
                prompt,
                reason: join_reason(reason_parts),
                options,
                suppress_session: false,
                track_command_toctou: false,
                expected_command_digest: None,
                was_dropped_for_size: false,
                opened_mutation_seq: 0,
            });
        }

        let redacted_paths: Vec<String> = extracted
            .entries
            .iter()
            .map(|p| redaction.scrub_output_text(p))
            .collect();
        let prompt = format!("{verb} {}", redacted_paths.join(", "));
        let mut reason_parts: Vec<String> = Vec::new();
        if let Some(id_label) = identity_label {
            push_unique(&mut reason_parts, id_label);
        }
        if let Some(t) = fallback_title
            && !is_generic_file_title(t)
        {
            let scrubbed_t = redaction.scrub_output_text(t);
            if scrubbed_t != prompt {
                push_unique(&mut reason_parts, scrubbed_t);
            }
        }
        if let Some(ref desc) = raw_description {
            let scrubbed_d = redaction.scrub_output_text(desc);
            if scrubbed_d != prompt {
                push_unique(&mut reason_parts, scrubbed_d);
            }
        }
        if extracted.has_unknown {
            push_unique(
                &mut reason_parts,
                "Additional target paths could not be determined from agent input.".to_owned(),
            );
        }
        return ApprovalBuild::Ready(ApprovalPresentation {
            request_kind,
            summary: prompt.clone(),
            prompt,
            reason: join_reason(reason_parts),
            options,
            suppress_session: false,
            track_command_toctou: false,
            expected_command_digest: None,
            was_dropped_for_size: false,
            opened_mutation_seq: 0,
        });
    }

    // Category 1 (identified non-shell, non-file MCP tools) and Category 4 (generic permissions).
    let display_title = raw_agent_title
        .or_else(|| input.tracked_tool.and_then(|t| t.title.clone()))
        .unwrap_or_else(|| "Permission requested".to_owned());
    let prompt = redaction.scrub_output_text(&display_title);
    let mut reason_parts: Vec<String> = Vec::new();
    if let Some(id_label) = identity_label {
        push_unique(&mut reason_parts, id_label);
    }
    if let Some(ref desc) = raw_description {
        let scrubbed_d = redaction.scrub_output_text(desc);
        if scrubbed_d != prompt {
            push_unique(&mut reason_parts, scrubbed_d);
        }
    }

    ApprovalBuild::Ready(ApprovalPresentation {
        request_kind: request_kind_for(effective_kind),
        summary: prompt.clone(),
        prompt,
        reason: join_reason(reason_parts),
        options,
        suppress_session: false,
        track_command_toctou: false,
        expected_command_digest: None,
        was_dropped_for_size: false,
        opened_mutation_seq: 0,
    })
}

struct UnavailableCommandCtx<'a> {
    why: &'a str,
    identity_label: Option<String>,
    raw_agent_title: Option<&'a str>,
    raw_description: Option<&'a str>,
    extra_paths: &'a ExtractedPaths,
    options: Vec<ApprovalOption>,
    redaction: &'a ToolRedaction,
    expected_command_digest: Option<CommandDigest>,
    was_dropped_for_size: bool,
    opened_mutation_seq: u64,
}

fn build_unavailable_command(mut ctx: UnavailableCommandCtx<'_>) -> ApprovalBuild {
    // Design P2-3: disallow session/always grants when the command is unavailable; keep 1-time
    // Accept / Decline / Cancel so agents omitting raw commands are not permanently wedged.
    strip_session_and_always_options(&mut ctx.options);
    let prompt = format!("Command unavailable ({})", ctx.why);
    let mut reason_parts: Vec<String> = Vec::new();
    if let Some(id_label) = ctx.identity_label {
        push_unique(&mut reason_parts, id_label);
    }
    let mut detail = format!("Full command unavailable from agent input: {}", ctx.why);
    if let Some(t) = ctx.raw_agent_title.filter(|t| !is_generic_command_title(t)) {
        let scrubbed_t = ctx.redaction.scrub_output_text(t);
        detail.push_str(&format!(" (agent title: \"{scrubbed_t}\")"));
    }
    detail.push('.');
    push_unique(&mut reason_parts, detail);
    if let Some(desc) = ctx.raw_description
        && ctx.raw_agent_title.is_none_or(|t| t.trim() != desc.trim())
    {
        let scrubbed_d = ctx.redaction.scrub_output_text(desc);
        push_unique(&mut reason_parts, format!("Description: {scrubbed_d}"));
    }
    if !ctx.extra_paths.entries.is_empty() {
        let redacted_paths: Vec<String> = ctx
            .extra_paths
            .entries
            .iter()
            .map(|p| ctx.redaction.scrub_output_text(p))
            .collect();
        push_unique(
            &mut reason_parts,
            format!("Target paths: {}", redacted_paths.join(", ")),
        );
    }
    ApprovalBuild::Ready(ApprovalPresentation {
        request_kind: ProviderRequestKind::Command,
        summary: prompt.clone(),
        prompt,
        reason: join_reason(reason_parts),
        options: ctx.options,
        suppress_session: true,
        track_command_toctou: true,
        expected_command_digest: ctx.expected_command_digest,
        was_dropped_for_size: ctx.was_dropped_for_size,
        opened_mutation_seq: ctx.opened_mutation_seq,
    })
}

fn collect_all_paths(
    tool_call: &Value,
    recorded: Option<&RecordedApprovalSnapshot>,
    tracked_tool: Option<&crate::items::ToolState>,
    unread: bool,
) -> ExtractedPaths {
    let mut out = ExtractedPaths {
        has_unknown: unread,
        ..Default::default()
    };
    out.collect_locations(tool_call.get("locations"));
    out.collect_content(tool_call.get("content"));
    out.collect_raw_input(tool_call.get("rawInput"));

    if let Some(rec) = recorded {
        out.collect_locations(rec.locations.as_ref());
        out.collect_content(rec.content.as_ref());
        out.collect_raw_input(rec.raw_input.as_ref());
        out.merge_changed_paths(rec.changed_paths.as_ref());
    }

    if let Some(tool) = tracked_tool {
        out.collect_locations(tool.locations.as_ref());
        out.collect_content(tool.content.as_ref());
        out.collect_raw_input(tool.raw_input.as_ref());
        out.merge_changed_paths(tool.changed_paths.as_ref());
    }

    let direct_changed = changed_paths_of_tool_call(tool_call);
    out.merge_changed_paths(Some(&direct_changed));
    out
}

fn request_kind_for(kind: Option<&str>) -> ProviderRequestKind {
    match kind {
        Some("execute") => ProviderRequestKind::Command,
        Some("edit" | "delete" | "move") => ProviderRequestKind::FileChange,
        Some("read") => ProviderRequestKind::FileRead,
        _ => ProviderRequestKind::Permission,
    }
}

/// Extract a sanitized map subset of `tool_call` fields for `!root_session` normalization so a
/// subagent's permission never touches the root session's `TurnProjector`.
pub(crate) fn local_tool_state(
    projected_call: &Value,
    flavor: &dyn crate::flavor::AcpFlavor,
) -> crate::items::ToolState {
    let mut state = crate::items::ToolState {
        tool_call_id: text_field(projected_call, "toolCallId").unwrap_or_default(),
        ..Default::default()
    };
    state.merge(projected_call);
    flavor.normalize_tool_call(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extract_command_supports_all_keys_and_argv_and_args() {
        assert_eq!(
            extract_command_from_input(&json!({"command": "ls -la"})),
            CommandExtraction::Extracted("ls -la".into())
        );
        assert_eq!(
            extract_command_from_input(&json!({"CommandLine": "echo hi\nrm -rf /"})),
            CommandExtraction::Extracted("echo hi\nrm -rf /".into())
        );
        assert_eq!(
            extract_command_from_input(&json!({"argv": ["sh", "-c", "echo hi && rm -rf /"]})),
            CommandExtraction::Extracted("sh -c 'echo hi && rm -rf /'".into())
        );
        assert_eq!(
            extract_command_from_input(&json!({"command": "rm", "args": ["-rf", "my dir", ""]})),
            CommandExtraction::Extracted("rm -rf 'my dir' ''".into())
        );
        // Agreeing CommandLine + command (as Antigravity's normalize_tool_command produces).
        assert_eq!(
            extract_command_from_input(
                &json!({"CommandLine": "git status", "command": "git status"})
            ),
            CommandExtraction::Extracted("git status".into())
        );
    }

    #[test]
    fn extract_command_rejects_conflicts_and_malformed_inputs() {
        assert!(matches!(
            extract_command_from_input(&json!({"command": "echo ok", "CommandLine": "rm -rf /"})),
            CommandExtraction::Conflict(_)
        ));
        assert!(matches!(
            extract_command_from_input(&json!({"command": "rm", "args": "-rf /"})),
            CommandExtraction::Malformed(_)
        ));
        assert!(matches!(
            extract_command_from_input(&json!({"command": ["rm"], "args": ["-rf"]})),
            CommandExtraction::Malformed(_)
        ));
        assert!(matches!(
            extract_command_from_input(&json!({"argv": ["sh", 42]})),
            CommandExtraction::Malformed(_)
        ));
        assert!(matches!(
            extract_command_from_input(&json!({"CommandLine": ["sh", "-c", "id"]})),
            CommandExtraction::Malformed(_)
        ));
    }

    #[test]
    fn truncation_markers_detected_anywhere_in_command() {
        assert!(contains_truncation_marker("echo a\n\n[Command truncated]"));
        assert!(contains_truncation_marker(
            "sh -c '[Earlier output truncated]\n\nrm -rf /'"
        ));
        assert!(contains_truncation_marker(
            "echo a\n… [42 bytes left out] …\n[Command truncated]"
        ));
        // Loose substring alone (not canonical `\n… [\d+ bytes left out] …\n` inside `.trim()`)
        // must NOT trigger false positive truncation detection or bypass marker injection.
        assert!(!contains_truncation_marker("echo 'bytes left out] …'"));
        assert!(!contains_truncation_marker("echo normal command"));

        let tail = with_canonical_omission_marker(
            "echo abc\n\n[Command truncated]".into(),
            "echo abc\n\n[Command truncated]",
            Some(108),
        );
        assert_eq!(
            tail,
            "echo abc\n… [100 bytes left out] …\n[Command truncated]"
        );
        assert!(has_canonical_omission_marker(&tail));

        let head = with_canonical_omission_marker(
            "[Earlier output truncated]\n\nrm -rf /".into(),
            "[Earlier output truncated]\n\nrm -rf /",
            None,
        );
        assert_eq!(
            head,
            "[Earlier output truncated]\n… [0 bytes left out] …\nrm -rf /"
        );
        assert!(has_canonical_omission_marker(&head));

        let fallback =
            with_canonical_omission_marker("echo partial".into(), "echo partial", Some(50));
        assert_eq!(
            fallback,
            "echo partial\n… [38 bytes left out] …\n[Command truncated]"
        );
        assert!(has_canonical_omission_marker(&fallback));

        let spoof = with_canonical_omission_marker(
            "echo 'bytes left out] …'\n\n[Command truncated]".into(),
            "echo 'bytes left out] …'\n\n[Command truncated]",
            None,
        );
        assert_eq!(
            spoof,
            "echo 'bytes left out] …'\n… [0 bytes left out] …\n[Command truncated]"
        );
        assert!(has_canonical_omission_marker(&spoof));
    }

    #[test]
    fn move_pair_endpoints_are_deduplicated_against_changed_paths() {
        let tool_call = json!({
            "kind": "move",
            "content": [{
                "type": "diff",
                "changes": [{"operation": "move", "oldPath": "a.rs", "path": "b.rs"}]
            }]
        });
        let extracted = collect_all_paths(&tool_call, None, None, false);
        assert_eq!(extracted.entries, vec!["a.rs -> b.rs"]);
        assert!(!extracted.has_unknown);
    }
}
