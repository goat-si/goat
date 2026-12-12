//! Antigravity native subagent transcripts (G25 phase 2C, owner 2026-12-01).
//!
//! Antigravity writes each subagent's whole run into GOAT's own managed profile:
//! `<profile>/antigravity-acp/brain/<parent>/.system_generated/subagents/<child>.json` (its state)
//! and `<profile>/antigravity-acp/brain/<child>/.system_generated/logs/transcript.jsonl`, one JSON
//! object per step: `type` (`SYSTEM_MESSAGE`, `USER_INPUT`, `PLANNER_RESPONSE`, `GENERIC` for a
//! tool's output), `status`, `created_at`, `content`, and for planner steps `model`, token counts
//! and `tool_calls[] {name, args}` (shapes read from agy 1.5.20 transcripts, 2026-12-01). The ACP
//! session itself reports only the prompt, so this reader is how a subagent's work, model, duration
//! and final answer reach the thread.
//!
//! The reader is bounded and redacted: the child id must be a hyphenated UUID and the file must
//! resolve inside the profile; at most [MAX_READ_BYTES] are read (the newest part of a larger file);
//! system messages (the agent's own instructions) are skipped; every kept text goes through
//! `goat2_secret_redaction::redact_text` and is cut to [MAX_TEXT_CHARS]; tool arguments are never
//! kept, only tool names; at most [MAX_STEPS] steps are kept (the newest).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

pub use crate::flavor::TranscriptSettlementPolicy;
use crate::items::parse_rfc3339_ms;

/// Idle quiet window after terminal assistant output before polling the session transcript for
/// `PLANNER_RESPONSE` with `status == "DONE"` and empty `tool_calls`.
pub const FAST_DONE_SETTLE_DELAY: Duration = Duration::from_secs(3);
/// Fallback poll interval while waiting for the session transcript to flush terminal `DONE`.
pub const FAST_DONE_POLL_INTERVAL: Duration = Duration::from_secs(10);
/// Maximum polling ceiling after assistant output goes quiet before falling back to normal
/// idle/silence settlement.
pub const FAST_DONE_CEILING: Duration = Duration::from_secs(30);

/// Default Antigravity transcript fast-`DONE` settlement policy (`3s` settle, `10s` poll, `30s`
/// ceiling).
pub fn default_settlement_policy() -> TranscriptSettlementPolicy {
    TranscriptSettlementPolicy {
        settle_delay: FAST_DONE_SETTLE_DELAY,
        poll_interval: FAST_DONE_POLL_INTERVAL,
        ceiling: FAST_DONE_CEILING,
    }
}

/// The most of one transcript the reader reads.
pub const MAX_READ_BYTES: u64 = 8 * 1024 * 1024;
/// The most steps a transcript yields (the newest are kept).
pub const MAX_STEPS: usize = goat2_contracts::limits::SUBAGENT_ACTIVITY_MAX_STEPS;
/// The longest text one step keeps, in UTF-16 units (the contract's `SubagentStep.text` bound).
pub const MAX_TEXT_CHARS: usize = goat2_contracts::limits::SUBAGENT_STEP_TEXT_MAX_UTF16;
/// The most tool names one step keeps, and the longest one.
pub const MAX_TOOLS: usize = 16;
pub const MAX_NAME_CHARS: usize = 200;
/// The most the kept steps may weigh together (serialized), newest kept (C5-40's bound).
pub const MAX_ACTIVITY_BYTES: usize = goat2_contracts::limits::SUBAGENT_ACTIVITY_MAX_BYTES;
const CUT_MARKER: &str = goat2_contracts::limits::TOOL_OUTPUT_TRUNCATED_MARKER;

/// What a step is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    /// The task or a follow-up the parent sent.
    Input,
    /// A model turn: its text and the tools it called.
    Model,
    /// A tool's output.
    ToolOutput,
}

/// One step of a subagent's run.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptStep {
    pub kind: StepKind,
    /// RFC 3339, as the transcript wrote it.
    pub at: Option<String>,
    pub model: Option<String>,
    /// Redacted and cut.
    pub text: Option<String>,
    pub tools: Vec<String>,
    pub error: bool,
}

/// What the reader found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SubagentTranscript {
    /// The newest model a step named.
    pub model: Option<String>,
    /// First to last step.
    pub duration_ms: Option<u64>,
    /// The last model answer without tool calls (else the last model text), redacted and cut.
    pub final_response: Option<String>,
    pub steps: Vec<TranscriptStep>,
    /// Older steps or bytes were left out.
    pub truncated: bool,
}

fn is_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// The transcript of child session `child` in `profile`, when the id is a UUID and the file
/// resolves inside the profile (no link out of it).
pub fn transcript_path(profile: &Path, child: &str) -> Option<PathBuf> {
    if profile.as_os_str().is_empty() || !is_uuid(child) {
        return None;
    }
    let path = profile
        .join("antigravity-acp")
        .join("brain")
        .join(child.to_ascii_lowercase())
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl");
    let resolved = path.canonicalize().ok()?;
    let root = profile.canonicalize().ok()?;
    (resolved.starts_with(&root) && resolved.is_file()).then_some(resolved)
}

/// Read and parse the transcript at `path` (see the module docs for the bounds).
pub fn read_transcript(path: &Path) -> std::io::Result<SubagentTranscript> {
    read_transcript_with(path, &|text| text.to_owned())
}

/// [read_transcript] with the session's own secrets replaced by `scrub` in every text before it
/// is cut (a secret straddling the cut would otherwise keep its prefix; review P1).
pub fn read_transcript_with(path: &Path, scrub: Scrub<'_>) -> std::io::Result<SubagentTranscript> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut cut = false;
    if len > MAX_READ_BYTES {
        file.seek(SeekFrom::Start(len - MAX_READ_BYTES))?;
        cut = true;
    }
    let mut bytes = Vec::new();
    file.take(MAX_READ_BYTES).read_to_end(&mut bytes)?;
    if cut {
        // The first line is partial.
        let start = bytes
            .iter()
            .position(|b| *b == b'\n')
            .map_or(bytes.len(), |p| p + 1);
        bytes.drain(..start);
    }
    let mut transcript = parse_transcript_with(&bytes, scrub);
    transcript.truncated |= cut;
    Ok(transcript)
}

/// `text` cut to at most `max` UTF-16 units, the marker included when it is cut.
pub(crate) fn bounded(text: &str, max: usize) -> String {
    if text.encode_utf16().count() <= max {
        return text.to_owned();
    }
    let budget = max.saturating_sub(CUT_MARKER.encode_utf16().count());
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        used += c.len_utf16();
        if used > budget {
            break;
        }
        out.push(c);
    }
    out.push_str(CUT_MARKER);
    out
}

/// Replaces the session's own secrets in a text (its GOAT MCP token, the instance home).
pub type Scrub<'a> = &'a dyn Fn(&str) -> String;

/// Maximum subagent descriptor JSON files scanned under a parent session's `.system_generated/subagents/`.
const MAX_SUBAGENT_DESCRIPTORS: usize = 256;
/// Maximum byte length of a single subagent descriptor JSON file.
const MAX_DESCRIPTOR_BYTES: u64 = 256 * 1024;

/// Look up a native child session id from `<profile>/antigravity-acp/brain/<parent>/.system_generated/subagents/*.json`
/// by its `subagentDescriptor.role` when the ACP wire update did not bind `child_session_id`.
/// Prefers `SUBAGENT_STATE_ALIVE`, then the newest `spawnStepIndex`.
pub fn find_child_session_by_role(profile: &Path, parent: &str, role: &str) -> Option<String> {
    let target_role = role.trim();
    if profile.as_os_str().is_empty() || !is_uuid(parent) || target_role.is_empty() {
        return None;
    }
    let root = profile.canonicalize().ok()?;
    let dir = profile
        .join("antigravity-acp")
        .join("brain")
        .join(parent.to_ascii_lowercase())
        .join(".system_generated")
        .join("subagents");
    let resolved_dir = dir.canonicalize().ok()?;
    if !resolved_dir.starts_with(&root) || !resolved_dir.is_dir() {
        return None;
    }
    let entries = std::fs::read_dir(&resolved_dir).ok()?;
    let mut best: Option<(bool, u64, String)> = None;
    for entry in entries.flatten().take(MAX_SUBAGENT_DESCRIPTORS) {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(resolved) = path.canonicalize() else {
            continue;
        };
        if !resolved.starts_with(&root) || !resolved.is_file() {
            continue;
        }
        let Ok(file) = std::fs::File::open(&resolved) else {
            continue;
        };
        let mut bytes = Vec::new();
        if file
            .take(MAX_DESCRIPTOR_BYTES)
            .read_to_end(&mut bytes)
            .is_err()
        {
            continue;
        }
        let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        let Some(map) = val.as_object() else {
            continue;
        };
        let Some(conv_id) = map
            .get("conversationId")
            .or_else(|| map.get("conversation_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| is_uuid(id))
        else {
            continue;
        };
        let descriptor_role = val
            .pointer("/subagentDescriptor/role")
            .or_else(|| val.pointer("/subagent_descriptor/role"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if !descriptor_role.eq_ignore_ascii_case(target_role) {
            continue;
        }
        let alive = map
            .get("state")
            .and_then(Value::as_str)
            .is_some_and(|s| s.eq_ignore_ascii_case("SUBAGENT_STATE_ALIVE"));
        let spawn_step = map
            .get("spawnStepIndex")
            .or_else(|| map.get("spawn_step_index"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let candidate = (alive, spawn_step, conv_id.to_ascii_lowercase());
        if best
            .as_ref()
            .is_none_or(|cur| (candidate.0, candidate.1) > (cur.0, cur.1))
        {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, id)| id)
}

/// Strip Antigravity's leading `Created At: ...` / `Completed At: ...` tool-output metadata lines
/// so step previews lead with the actual tool output rather than raw timestamps.
fn strip_tool_output_timestamps(text: &str) -> &str {
    let mut rest = text;
    for _ in 0..4 {
        let trimmed = rest.trim_start_matches([' ', '\t']);
        if trimmed.starts_with("Created At:") || trimmed.starts_with("Completed At:") {
            match trimmed.find('\n') {
                Some(idx) => rest = &trimmed[idx + 1..],
                None => return "",
            }
        } else {
            break;
        }
    }
    rest.trim()
}

/// The shared ruleset, then the session's own secrets, then the cut: in this order, so nothing a
/// rule or the scrub would hide is cut in half first.
fn kept_text(value: Option<&Value>, scrub: Scrub<'_>, strip_timestamps: bool) -> Option<String> {
    let raw = value?.as_str()?.trim();
    let text = if strip_timestamps {
        strip_tool_output_timestamps(raw)
    } else {
        raw
    };
    (!text.is_empty()).then(|| {
        bounded(
            &scrub(&goat2_secret_redaction::redact_text(text)),
            MAX_TEXT_CHARS,
        )
    })
}

fn one_line(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim();
    // The contract's name rule: no control or line-separator characters.
    (!text.is_empty()
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')))
    .then(|| text.to_owned())
    .filter(|t| t.encode_utf16().count() <= MAX_NAME_CHARS)
}

/// Parse transcript lines; a line that is not a JSON object is skipped.
pub fn parse_transcript(bytes: &[u8]) -> SubagentTranscript {
    parse_transcript_with(bytes, &|text| text.to_owned())
}

/// [parse_transcript] with `scrub` applied to every text before it is cut; a model or tool name
/// `scrub` would change is dropped (no model or tool is named by a secret).
pub fn parse_transcript_with(bytes: &[u8], scrub: Scrub<'_>) -> SubagentTranscript {
    let name = |value: Option<&Value>| one_line(value).filter(|name| scrub(name) == *name);
    let text = String::from_utf8_lossy(bytes);
    let mut transcript = SubagentTranscript::default();
    let (mut first_ms, mut last_ms): (Option<i64>, Option<i64>) = (None, None);
    let mut final_without_tools: Option<String> = None;
    let mut last_model_text: Option<String> = None;
    for line in text.lines() {
        let Ok(Value::Object(step)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let at = one_line(step.get("created_at"));
        if let Some(ms) = at.as_deref().and_then(parse_rfc3339_ms) {
            first_ms = Some(first_ms.map_or(ms, |f| f.min(ms)));
            last_ms = Some(last_ms.map_or(ms, |l| l.max(ms)));
        }
        let error = step.get("status").and_then(Value::as_str) == Some("ERROR")
            || step.get("error").is_some_and(names_an_error);
        let kind = match step.get("type").and_then(Value::as_str) {
            Some("USER_INPUT") => StepKind::Input,
            Some("PLANNER_RESPONSE") => StepKind::Model,
            Some("GENERIC") => StepKind::ToolOutput,
            // SYSTEM_MESSAGE (the agent's instructions) and unknown kinds are not shown.
            _ => continue,
        };
        let model = (kind == StepKind::Model)
            .then(|| name(step.get("model")))
            .flatten();
        if model.is_some() {
            transcript.model = model.clone();
        }
        let tools: Vec<String> = step
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|call| name(call.get("name")))
            .take(MAX_TOOLS)
            .collect();
        let text = kept_text(step.get("content"), scrub, kind == StepKind::ToolOutput);
        if kind == StepKind::Model
            && let Some(text) = &text
        {
            last_model_text = Some(text.clone());
            if tools.is_empty() {
                final_without_tools = Some(text.clone());
            }
        }
        transcript.steps.push(TranscriptStep {
            kind,
            at,
            model,
            text,
            tools,
            error,
        });
    }
    if transcript.steps.len() > MAX_STEPS {
        let extra = transcript.steps.len() - MAX_STEPS;
        transcript.steps.drain(..extra);
        transcript.truncated = true;
    }
    transcript.final_response = final_without_tools.or(last_model_text);
    transcript.duration_ms = first_ms
        .zip(last_ms)
        .and_then(|(f, l)| u64::try_from(l - f).ok());
    transcript
}

impl SubagentTranscript {
    /// The contract's reply-only activity (C5-40): the newest steps that fit in
    /// [MAX_ACTIVITY_BYTES] serialized, oldest first; `truncated` when any step or byte was left out.
    pub fn activity(&self) -> goat2_contracts::SubagentActivity {
        use goat2_contracts::{SubagentStep, SubagentStepKind};
        // {"steps":[],"truncated":false} plus one comma per step.
        let mut total = 32;
        let mut steps = Vec::new();
        let mut truncated = self.truncated;
        for step in self.steps.iter().rev() {
            let kept = SubagentStep {
                kind: match step.kind {
                    StepKind::Input => SubagentStepKind::Input,
                    StepKind::Model => SubagentStepKind::Model,
                    StepKind::ToolOutput => SubagentStepKind::ToolOutput,
                },
                at: step
                    .at
                    .as_ref()
                    .and_then(|at| serde_json::from_value(Value::String(at.clone())).ok()),
                model: step.model.clone(),
                text: step.text.clone(),
                tools: (!step.tools.is_empty()).then(|| step.tools.clone()),
                error: step.error.then_some(true),
            };
            let Ok(bytes) = serde_json::to_vec(&kept) else {
                truncated = true;
                continue;
            };
            if total + bytes.len() + 1 > MAX_ACTIVITY_BYTES {
                truncated = true;
                break;
            }
            total += bytes.len() + 1;
            steps.push(kept);
        }
        if steps.len() < self.steps.len() {
            truncated = true;
        }
        steps.reverse();
        goat2_contracts::SubagentActivity { steps, truncated }
    }
}

/// True when `value` is a hyphenated UUID accepted as an Antigravity session or subagent id.
pub fn is_valid_session_id(value: &str) -> bool {
    is_uuid(value)
}

/// A step's `error` field names an error: an empty value (`""`, `{}`, `[]`, `0`, `false`,
/// `null`) is a step without one, so it never shows as failed.
fn names_an_error(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(set) => *set,
        Value::Number(number) => number.as_f64().is_none_or(|n| n != 0.0),
        Value::String(text) => !text.trim().is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
    }
}

/// Baseline position in a session's `transcript.jsonl` recorded when a turn or steered prompt
/// starts, so prior turns' `DONE` steps can never falsely settle the new turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TranscriptBaseline {
    /// Number of valid JSON object steps observed when the baseline was captured.
    pub step_count: usize,
    /// File length in bytes when the baseline was captured.
    pub file_len: u64,
    /// Highest numeric `step_index` observed when the baseline was captured, if present.
    pub last_step_index: Option<u64>,
}

/// Outcome of inspecting a session's `transcript.jsonl` relative to a [TranscriptBaseline].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranscriptTurnState {
    /// True when at least one new step appeared after the baseline and the latest step in the
    /// transcript is a `PLANNER_RESPONSE` with `status == "DONE"` and empty `tool_calls`.
    pub turn_done: bool,
    /// True when at least one `PLANNER_RESPONSE` step after the baseline carried non-zero token
    /// counts.
    pub has_turn_usage: bool,
    /// Cumulative and last-step token usage aggregated from `PLANNER_RESPONSE` steps in the
    /// transcript (`None` when total usage is zero).
    pub usage: Option<goat2_contracts::ThreadTokenUsageSnapshot>,
    /// Current transcript position (for advancing a baseline on steer or next turn).
    pub latest_baseline: TranscriptBaseline,
}

fn clamp_wire_u64(value: u64) -> u64 {
    value.min(goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER)
}

fn safe_token_u64(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    if let Some(n) = value.as_u64() {
        return Some(clamp_wire_u64(n));
    }
    if let Some(n) = value.as_i64() {
        return u64::try_from(n).ok().map(clamp_wire_u64);
    }
    let f = value.as_f64()?;
    if !f.is_finite() || f < 0.0 {
        return None;
    }
    Some(clamp_wire_u64(f.round() as u64))
}

fn read_bounded_transcript(path: &Path) -> std::io::Result<(Vec<u8>, u64, bool)> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut cut = false;
    if len > MAX_READ_BYTES {
        file.seek(SeekFrom::Start(len - MAX_READ_BYTES))?;
        cut = true;
    }
    let mut bytes = Vec::new();
    file.take(MAX_READ_BYTES).read_to_end(&mut bytes)?;
    if cut {
        let start = bytes
            .iter()
            .position(|b| *b == b'\n')
            .map_or(bytes.len(), |p| p + 1);
        bytes.drain(..start);
    }
    Ok((bytes, len, cut))
}

/// Capture the current baseline of `session_id`'s `transcript.jsonl` inside `profile`.
/// Returns [TranscriptBaseline::default] if the file does not exist yet or cannot be read.
pub fn read_session_baseline(profile: &Path, session_id: &str) -> TranscriptBaseline {
    let Some(path) = transcript_path(profile, session_id) else {
        return TranscriptBaseline::default();
    };
    read_session_turn(&path, TranscriptBaseline::default())
        .map(|state| state.latest_baseline)
        .unwrap_or_default()
}

/// Inspect `session_id`'s `transcript.jsonl` inside `profile` (reusing UUID + profile
/// canonicalization symlink-safety checks) relative to `baseline`.
pub fn inspect_session_turn(
    profile: &Path,
    session_id: &str,
    baseline: TranscriptBaseline,
) -> Option<TranscriptTurnState> {
    let path = transcript_path(profile, session_id)?;
    read_session_turn(&path, baseline).ok()
}

/// Read and inspect the session transcript at `path` relative to `baseline`.
pub fn read_session_turn(
    path: &Path,
    baseline: TranscriptBaseline,
) -> std::io::Result<TranscriptTurnState> {
    let (bytes, file_len, truncated) = read_bounded_transcript(path)?;
    Ok(parse_session_turn_with_meta(
        &bytes, file_len, truncated, baseline,
    ))
}

/// The most of a child's transcript read to find its latest step.
pub const CHILD_IDLE_TAIL_BYTES: u64 = 1024 * 1024;
/// How often the running native subagents of a turn are checked for an idle end.
pub const CHILD_IDLE_POLL_INTERVAL: Duration = Duration::from_secs(5);
/// A child is checked only after its own wire activity was quiet this long.
pub const CHILD_IDLE_QUIET: Duration = Duration::from_secs(3);

/// Whether agy's record of child `child` under root session `parent`
/// (`brain/<parent>/.system_generated/subagents/<child>.json`) says the parent stopped it:
/// `state: SUBAGENT_STATE_KILLED`, which a `manage_subagents` kill writes; a killed child never
/// reports or wakes again. False when the record is missing, larger than a record can be, sits in
/// a folder that resolves outside the profile, is itself a link (opened without following it, so a
/// link swapped in after the folder check is refused), names another conversation, or does not
/// parse (a record caught mid-write reads whole on a later look).
pub fn child_killed(profile: &Path, parent: &str, child: &str) -> bool {
    if profile.as_os_str().is_empty() || !is_uuid(parent) || !is_uuid(child) {
        return false;
    }
    let child = child.to_ascii_lowercase();
    let folder = profile
        .join("antigravity-acp")
        .join("brain")
        .join(parent.to_ascii_lowercase())
        .join(".system_generated")
        .join("subagents");
    let (Ok(folder), Ok(root)) = (folder.canonicalize(), profile.canonicalize()) else {
        return false;
    };
    if !folder.starts_with(&root) || !folder.is_dir() {
        return false;
    }
    let Some(file) = open_record_no_follow(&folder.join(format!("{child}.json"))) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file
        .take(MAX_DESCRIPTOR_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_DESCRIPTOR_BYTES
    {
        return false;
    }
    let Ok(Value::Object(record)) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    let names_child = record
        .get("conversationId")
        .or_else(|| record.get("conversation_id"))
        .and_then(Value::as_str)
        .is_none_or(|id| id.trim().eq_ignore_ascii_case(&child));
    names_child
        && record
            .get("state")
            .and_then(Value::as_str)
            .is_some_and(|state| state.trim().eq_ignore_ascii_case("SUBAGENT_STATE_KILLED"))
}

/// Open a record for reading without following a link at its own name, and only when what was
/// opened is a regular file (checked on the open file, not the path). On Unix the open does not
/// block either, so a FIFO swapped in for the record cannot hold the reading thread before the
/// regular-file check refuses it (a regular file reads the same with `O_NONBLOCK`).
fn open_record_no_follow(path: &Path) -> Option<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    match std::fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_symlink() => {}
        _ => return None,
    }
    let file = options.open(path).ok()?;
    file.metadata().ok()?.is_file().then_some(file)
}

/// Whether child session `child` in `profile` is idle: its transcript's latest step is a
/// `PLANNER_RESPONSE` with `status == "DONE"` and no tool calls, which is how agy 1.5 leaves a
/// subagent that finished (it stays alive and waits for a message; there is no completed state).
/// Reads only the file's tail; None while the child works, when the last line is still being
/// written or longer than the tail, or when the transcript cannot be read.
pub fn child_idle(
    profile: &Path,
    child: &str,
    scrub: Scrub<'_>,
) -> Option<crate::flavor::ChildIdle> {
    let path = transcript_path(profile, child)?;
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(CHILD_IDLE_TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(CHILD_IDLE_TAIL_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    parse_child_idle(&bytes, start, scrub)
}

/// The length of child session `child`'s transcript in `profile`: 0 when the child has none yet,
/// None when it cannot be told (not a UUID, no profile, a file that cannot be read or resolves
/// outside the profile). The transcript only grows, so a step that starts at or after this
/// length was written after it was taken.
pub fn child_record_len(profile: &Path, child: &str) -> Option<u64> {
    if profile.as_os_str().is_empty() || !is_uuid(child) {
        return None;
    }
    if let Some(path) = transcript_path(profile, child) {
        return std::fs::metadata(path).ok().map(|meta| meta.len());
    }
    let path = profile
        .join("antigravity-acp")
        .join("brain")
        .join(child.to_ascii_lowercase())
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl");
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(0),
        _ => None,
    }
}

/// [child_idle] on the bytes of a transcript tail that starts at byte `start` of the file.
pub fn parse_child_idle(
    bytes: &[u8],
    start: u64,
    scrub: Scrub<'_>,
) -> Option<crate::flavor::ChildIdle> {
    let end = bytes
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(0, |at| at + 1);
    let trimmed = &bytes[..end];
    let line_start = match trimmed.iter().rposition(|b| *b == b'\n') {
        Some(at) => at + 1,
        // One line that may have begun before the tail.
        None if start > 0 => return None,
        None => 0,
    };
    let Ok(Value::Object(step)) = serde_json::from_slice::<Value>(&trimmed[line_start..]) else {
        return None;
    };
    let done = step.get("type").and_then(Value::as_str) == Some("PLANNER_RESPONSE")
        && step.get("status").and_then(Value::as_str) == Some("DONE")
        && match step.get("tool_calls") {
            None | Some(Value::Null) => true,
            Some(Value::Array(calls)) => calls.is_empty(),
            Some(_) => false,
        };
    done.then(|| crate::flavor::ChildIdle {
        final_response: kept_text(step.get("content"), scrub, false),
        step_offset: start + line_start as u64,
        stopped: false,
    })
}

/// Parse session transcript lines relative to `baseline`, detecting terminal `PLANNER_RESPONSE`
/// (`status == "DONE"`, empty `tool_calls`) and aggregating cumulative + last-step token usage.
pub fn parse_session_turn(bytes: &[u8], baseline: TranscriptBaseline) -> TranscriptTurnState {
    parse_session_turn_with_meta(bytes, bytes.len() as u64, false, baseline)
}

fn parse_session_turn_with_meta(
    bytes: &[u8],
    file_len: u64,
    truncated: bool,
    baseline: TranscriptBaseline,
) -> TranscriptTurnState {
    let text = String::from_utf8_lossy(bytes);
    let mut step_count: usize = 0;
    let mut max_step_index: Option<u64> = None;

    let mut total_input: u64 = 0;
    let mut total_cached: u64 = 0;
    let mut total_output: u64 = 0;
    let mut total_reasoning: u64 = 0;
    let mut total_processed: u64 = 0;
    let mut saw_input = false;
    let mut saw_cached = false;
    let mut saw_output = false;
    let mut saw_reasoning = false;

    let mut last_input: Option<u64> = None;
    let mut last_cached: Option<u64> = None;
    let mut last_output: Option<u64> = None;
    let mut last_reasoning: Option<u64> = None;
    let mut last_used: Option<u64> = None;
    let mut last_model: Option<String> = None;

    let mut saw_new_step = false;
    let mut turn_done = false;
    let mut has_turn_usage = false;
    let mut saw_user_input_in_tail = false;
    let file_grew = file_len > baseline.file_len;

    for line in text.lines() {
        let Ok(Value::Object(step)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let current_ordinal = step_count;
        step_count += 1;

        let step_idx = step.get("step_index").and_then(Value::as_u64);
        if let Some(idx) = step_idx {
            max_step_index = Some(max_step_index.map_or(idx, |m| m.max(idx)));
        }

        let step_type = step.get("type").and_then(Value::as_str);
        if step_type == Some("USER_INPUT") {
            saw_user_input_in_tail = true;
        }

        let is_after_baseline =
            if let (Some(idx), Some(base_idx)) = (step_idx, baseline.last_step_index) {
                idx > base_idx
            } else if !truncated {
                current_ordinal >= baseline.step_count
            } else if file_grew {
                saw_user_input_in_tail
            } else {
                false
            };

        if step_type == Some("PLANNER_RESPONSE") {
            if let Some(model) = step.get("model").and_then(Value::as_str) {
                last_model = Some(model.to_owned());
            }
            let input = safe_token_u64(step.get("input_tokens"));
            let cached = safe_token_u64(step.get("cache_read_tokens"));
            let output = safe_token_u64(step.get("output_tokens"));
            let reasoning = safe_token_u64(step.get("reasoning_output_tokens"));
            if input.is_some() || cached.is_some() || output.is_some() || reasoning.is_some() {
                let in_val = input.unwrap_or(0);
                let cache_val = cached.unwrap_or(0);
                let out_val = output.unwrap_or(0);
                let base_used = in_val.max(cache_val).saturating_add(out_val);
                let step_used = clamp_wire_u64(if base_used > 0 {
                    base_used
                } else {
                    reasoning.unwrap_or(0)
                });
                if let Some(v) = input {
                    saw_input = true;
                    total_input = clamp_wire_u64(total_input.saturating_add(v));
                }
                if let Some(v) = cached {
                    saw_cached = true;
                    total_cached = clamp_wire_u64(total_cached.saturating_add(v));
                }
                if let Some(v) = output {
                    saw_output = true;
                    total_output = clamp_wire_u64(total_output.saturating_add(v));
                }
                if let Some(v) = reasoning {
                    saw_reasoning = true;
                    total_reasoning = clamp_wire_u64(total_reasoning.saturating_add(v));
                }
                total_processed = clamp_wire_u64(total_processed.saturating_add(step_used));
                last_input = input;
                last_cached = cached;
                last_output = output;
                last_reasoning = reasoning;
                last_used = Some(step_used);
                if is_after_baseline && step_used > 0 {
                    has_turn_usage = true;
                }
            }
        }

        if is_after_baseline {
            saw_new_step = true;
            if step_type == Some("PLANNER_RESPONSE") {
                let status_done = step.get("status").and_then(Value::as_str) == Some("DONE");
                let has_tool_calls = match step.get("tool_calls") {
                    None | Some(Value::Null) => false,
                    Some(Value::Array(calls)) => !calls.is_empty(),
                    Some(_) => true,
                };
                turn_done = status_done && !has_tool_calls;
            } else {
                turn_done = false;
            }
        }
    }

    let used_tokens = last_used
        .filter(|v| *v > 0)
        .or_else(|| (total_processed > 0).then_some(total_processed));
    let mut usage = used_tokens.map(|used_tokens| goat2_contracts::ThreadTokenUsageSnapshot {
        used_tokens,
        total_processed_tokens: Some(total_processed),
        max_tokens: None,
        input_tokens: saw_input.then_some(total_input),
        cached_input_tokens: saw_cached.then_some(total_cached),
        output_tokens: saw_output.then_some(total_output),
        reasoning_output_tokens: saw_reasoning.then_some(total_reasoning),
        last_used_tokens: last_used,
        last_input_tokens: last_input,
        last_cached_input_tokens: last_cached,
        last_output_tokens: last_output,
        last_reasoning_output_tokens: last_reasoning,
        tool_uses: None,
        duration_ms: None,
        auto_compact_threshold: None,
        compacts_automatically: None,
        cost: None,
    });
    if let Some(usage) = usage.as_mut() {
        crate::context_limits::apply(usage, None, last_model.as_deref());
    }

    TranscriptTurnState {
        turn_done: saw_new_step && turn_done,
        has_turn_usage,
        usage,
        latest_baseline: TranscriptBaseline {
            step_count,
            file_len,
            last_step_index: max_step_index,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(unix)]
    const CHILD: &str = "1bd56ad6-8454-440f-8cd8-e7a90e0bc654";

    fn lines(steps: &[Value]) -> Vec<u8> {
        steps
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            .into_bytes()
    }

    /// The step shapes agy 1.5.20 writes (contents replaced).
    fn run() -> Vec<Value> {
        vec![
            json!({"step_index":0, "source":"SYSTEM", "type":"SYSTEM_MESSAGE", "status":"DONE", "created_at":"2026-12-01T03:00:00Z", "content":"SYSTEM_CANARY instructions"}),
            json!({"step_index":1, "source":"USER_EXPLICIT", "type":"USER_INPUT", "status":"DONE", "created_at":"2026-12-01T03:00:01Z", "content":"Find the failing test"}),
            json!({"step_index":2, "source":"MODEL", "type":"PLANNER_RESPONSE", "status":"DONE", "created_at":"2026-12-01T03:00:05Z",
                   "model":"gemini-4-neon-high", "input_tokens":100, "cache_read_tokens":0, "output_tokens":20, "thinking":"THINKING_CANARY",
                   "content":"Running the tests.", "tool_calls":[{"name":"run_command", "args":{"CommandLine":"ARGS_CANARY cargo test"}}]}),
            json!({"step_index":3, "source":"MODEL", "type":"GENERIC", "status":"DONE", "created_at":"2026-12-01T03:01:05Z", "content":"test a ... FAILED with token sk-ant-api03-SECRETSECRETSECRETSECRETSECRETSECRET"}),
            json!({"step_index":4, "source":"MODEL", "type":"PLANNER_RESPONSE", "status":"DONE", "created_at":"2026-12-01T03:02:00Z",
                   "model":"gemini-4-neon-high", "content":"The failing test is a.", "tool_calls":[]}),
        ]
    }

    #[test]
    fn a_run_yields_steps_model_duration_and_final_answer() {
        let transcript = parse_transcript(&lines(&run()));
        assert_eq!(transcript.model.as_deref(), Some("gemini-4-neon-high"));
        // First to last step, the instructions' step included.
        assert_eq!(transcript.duration_ms, Some(120_000));
        assert_eq!(
            transcript.final_response.as_deref(),
            Some("The failing test is a.")
        );
        let kinds: Vec<_> = transcript.steps.iter().map(|s| s.kind).collect();
        assert_eq!(
            kinds,
            [
                StepKind::Input,
                StepKind::Model,
                StepKind::ToolOutput,
                StepKind::Model
            ]
        );
        assert_eq!(transcript.steps[1].tools, ["run_command"]);
        let activity = transcript.activity();
        assert!(!activity.truncated);
        let wire = serde_json::to_value(&activity).unwrap();
        assert_eq!(wire["steps"][1]["kind"], "model");
        assert_eq!(wire["steps"][1]["tools"], json!(["run_command"]));
        assert_eq!(wire["steps"][1]["model"], "gemini-4-neon-high");
        assert_eq!(wire["steps"][2]["kind"], "tool_output");
        assert!(wire["steps"][0].get("error").is_none());
        assert!(!transcript.truncated);
        let shown = format!("{transcript:?}");
        for hidden in [
            "SYSTEM_CANARY",
            "THINKING_CANARY",
            "ARGS_CANARY",
            "SECRETSECRET",
        ] {
            assert!(
                !shown.contains(hidden),
                "{hidden} reached the reader's output"
            );
        }
    }

    #[test]
    fn bounds_hold_for_long_texts_many_steps_and_bad_lines() {
        let mut steps = vec![
            json!("not an object"),
            json!({"type":"GENERIC", "content":"x".repeat(10_000)}),
        ];
        for n in 0..(MAX_STEPS + 5) {
            steps.push(json!({"type":"PLANNER_RESPONSE", "content":format!("step {n}"), "tool_calls":(0..40).map(|i| json!({"name":format!("tool{i}")})).collect::<Vec<_>>()}));
        }
        let mut bytes = lines(&steps);
        bytes.extend_from_slice(b"\n{broken");
        let transcript = parse_transcript(&bytes);
        assert_eq!(transcript.steps.len(), MAX_STEPS);
        assert!(transcript.truncated);
        assert_eq!(
            transcript.steps.last().unwrap().text.as_deref(),
            Some(&*format!("step {}", MAX_STEPS + 4))
        );
        assert!(transcript.steps.iter().all(|s| s.tools.len() <= MAX_TOOLS));
        let long = parse_transcript(&lines(&[
            json!({"type":"GENERIC", "content":"x".repeat(10_000)}),
        ]));
        let text = long.steps[0].text.as_deref().unwrap();
        assert_eq!(text.encode_utf16().count(), MAX_TEXT_CHARS);
        assert!(text.ends_with(CUT_MARKER));
        // Astral characters count two UTF-16 units each.
        let wide = parse_transcript(&lines(&[
            json!({"type":"GENERIC", "content":"😀".repeat(5000)}),
        ]));
        assert!(
            wide.steps[0]
                .text
                .as_deref()
                .unwrap()
                .encode_utf16()
                .count()
                <= MAX_TEXT_CHARS
        );
        // Long texts in every step: the newest steps that fit in the total are kept.
        let heavy: Vec<Value> = (0..MAX_STEPS)
            .map(|n| json!({"type":"GENERIC", "content":format!("{n} {}", "z".repeat(8000))}))
            .collect();
        let heavy = parse_transcript(&lines(&heavy)).activity();
        assert!(heavy.truncated);
        assert!(heavy.steps.len() < MAX_STEPS && !heavy.steps.is_empty());
        assert!(
            heavy
                .steps
                .last()
                .and_then(|s| s.text.as_deref())
                .unwrap()
                .starts_with(&format!("{} ", MAX_STEPS - 1))
        );
        // The contract's own serializer accepts it (it refuses anything over the bound).
        let bytes = serde_json::to_vec(&heavy).expect("within the contract bound");
        assert!(bytes.len() <= MAX_ACTIVITY_BYTES);
        let round: goat2_contracts::SubagentActivity = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(round, heavy);
        // A model that only called tools: its last text is the answer.
        let only_tools = parse_transcript(&lines(&[
            json!({"type":"PLANNER_RESPONSE", "content":"working", "tool_calls":[{"name":"x"}]}),
        ]));
        assert_eq!(only_tools.final_response.as_deref(), Some("working"));
        assert_eq!(parse_transcript(b""), SubagentTranscript::default());
    }

    #[cfg(unix)]
    #[test]
    fn only_a_uuid_inside_the_profile_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        let logs = profile.join(format!(
            "antigravity-acp/brain/{CHILD}/.system_generated/logs"
        ));
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("transcript.jsonl"), lines(&run())).unwrap();
        let path = transcript_path(&profile, &CHILD.to_ascii_uppercase()).expect("found");
        assert_eq!(read_transcript(&path).unwrap().steps.len(), 4);
        for bad in ["../x", "not-a-uuid", "", &format!("{CHILD}/../{CHILD}")] {
            assert_eq!(transcript_path(&profile, bad), None, "{bad}");
        }
        assert_eq!(transcript_path(Path::new(""), CHILD), None);
        // A transcript linked from outside the profile is not read.
        let other = "2bd56ad6-8454-440f-8cd8-e7a90e0bc654";
        let outside = dir.path().join("outside.jsonl");
        std::fs::write(&outside, lines(&run())).unwrap();
        let link_dir = profile.join(format!(
            "antigravity-acp/brain/{other}/.system_generated/logs"
        ));
        std::fs::create_dir_all(&link_dir).unwrap();
        std::os::unix::fs::symlink(&outside, link_dir.join("transcript.jsonl")).unwrap();
        assert_eq!(transcript_path(&profile, other), None);
    }

    #[test]
    fn a_large_file_keeps_its_newest_part() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transcript.jsonl");
        let filler = json!({"type":"GENERIC", "content":"y".repeat(1024)}).to_string();
        let mut body = String::new();
        while (body.len() as u64) < MAX_READ_BYTES + 4096 {
            body.push_str(&filler);
            body.push('\n');
        }
        body.push_str(&json!({"type":"PLANNER_RESPONSE", "content":"last answer"}).to_string());
        std::fs::write(&path, body).unwrap();
        let transcript = read_transcript(&path).unwrap();
        assert!(transcript.truncated);
        assert_eq!(transcript.final_response.as_deref(), Some("last answer"));
        assert!(transcript.steps.len() <= MAX_STEPS);
    }

    #[test]
    fn the_sessions_own_token_and_home_never_reach_the_activity() {
        // Review P1 (cc-03): GOAT's MCP token is 64 bare hex characters, which the shared ruleset
        // does not catch; the session's own redaction must, before any text is cut.
        let token = "a1".repeat(32);
        let home = "/Users/someone/.goat2-dev/providers/antigravity/abc";
        let redaction = crate::tool_redaction::ToolRedaction::new(&token, Some(Path::new(home)));
        let scrub = |text: &str| redaction.replace_all(text);
        // A token that straddles the 4096-unit cut, starting 20 units before it.
        let straddle = format!(
            "{}{token}",
            "x".repeat(MAX_TEXT_CHARS - 20 - CUT_MARKER.encode_utf16().count())
        );
        let steps = lines(&[
            json!({"type":"GENERIC", "content":token.clone()}),
            json!({"type":"GENERIC", "content":format!("x-goat-token: {token}")}),
            json!({"type":"GENERIC", "content":format!("config at {home}/antigravity-acp/mcp.json")}),
            json!({"type":"GENERIC", "content":straddle}),
            json!({"type":"PLANNER_RESPONSE", "model":format!("m-{token}"), "content":format!("{}{token}", "y".repeat(MAX_TEXT_CHARS - 30)),
                   "tool_calls":[{"name":format!("t{token}")}, {"name":"run_command"}]}),
        ]);
        // Fail-before: the shared ruleset alone leaves the token in.
        let plain = serde_json::to_string(&parse_transcript(&steps).activity()).unwrap();
        assert!(plain.contains(&token));
        assert!(plain.contains(&token[..20]));
        let transcript = parse_transcript_with(&steps, &scrub);
        let activity = serde_json::to_string(&transcript.activity()).unwrap();
        let answer = transcript.final_response.clone().unwrap();
        // No piece of the token survives, not even the prefix a cut would leave.
        for leaked in [&token[..12], home] {
            assert!(!activity.contains(leaked), "{activity}");
            assert!(!answer.contains(leaked), "{answer}");
        }
        assert_eq!(transcript.model, None);
        assert_eq!(transcript.steps[4].tools, ["run_command"]);
        assert!(activity.contains(crate::tool_redaction::REDACTED_CREDENTIAL));
        assert!(transcript.steps.iter().all(|s| {
            s.text
                .as_deref()
                .is_none_or(|t| t.encode_utf16().count() <= MAX_TEXT_CHARS)
        }));
    }

    #[test]
    fn default_settlement_policy_matches_spec_durations() {
        let policy = default_settlement_policy();
        assert_eq!(policy.settle_delay, Duration::from_secs(3));
        assert_eq!(policy.poll_interval, Duration::from_secs(10));
        assert_eq!(policy.ceiling, Duration::from_secs(30));
    }

    #[test]
    fn session_turn_done_requires_new_terminal_planner_response_without_tool_calls() {
        // Turn 1 completes cleanly with terminal PLANNER_RESPONSE (status: DONE, tool_calls: []).
        let turn1 = run();
        let state1 = parse_session_turn(&lines(&turn1), TranscriptBaseline::default());
        assert!(state1.turn_done);
        assert!(state1.has_turn_usage);
        assert_eq!(state1.latest_baseline.step_count, 5);
        assert_eq!(state1.latest_baseline.last_step_index, Some(4));

        // Turn 2 starts from Turn 1's baseline: prior DONE must NEVER falsely settle Turn 2.
        let before_turn2 = parse_session_turn(&lines(&turn1), state1.latest_baseline);
        assert!(!before_turn2.turn_done);
        assert!(!before_turn2.has_turn_usage);

        // Turn 2 appends USER_INPUT + PLANNER_RESPONSE with non-empty tool_calls: NOT done.
        let mut turn2 = turn1.clone();
        turn2.push(
            json!({"step_index":5, "type":"USER_INPUT", "status":"DONE", "content":"Run tests"}),
        );
        turn2.push(
            json!({"step_index":6, "type":"PLANNER_RESPONSE", "status":"DONE",
            "input_tokens":200, "cache_read_tokens":80, "output_tokens":40,
            "content":"Running tests.", "tool_calls":[{"name":"run_command"}]}),
        );
        let in_flight_tool = parse_session_turn(&lines(&turn2), state1.latest_baseline);
        assert!(
            !in_flight_tool.turn_done,
            "non-empty tool_calls must never settle early"
        );
        assert!(in_flight_tool.has_turn_usage);

        // Tool output arrives (GENERIC): still NOT done.
        turn2.push(json!({"step_index":7, "type":"GENERIC", "status":"DONE", "content":"ok"}));
        assert!(!parse_session_turn(&lines(&turn2), state1.latest_baseline).turn_done);

        // Planner still streaming (status != DONE): still NOT done.
        let mut streaming = turn2.clone();
        streaming.push(
            json!({"step_index":8, "type":"PLANNER_RESPONSE", "status":"RUNNING",
            "content":"Almost done", "tool_calls":[]}),
        );
        assert!(!parse_session_turn(&lines(&streaming), state1.latest_baseline).turn_done);

        // Planner status ERROR: NOT done.
        let mut errored = turn2.clone();
        errored.push(
            json!({"step_index":8, "type":"PLANNER_RESPONSE", "status":"ERROR",
            "content":"Failed", "tool_calls":[]}),
        );
        assert!(!parse_session_turn(&lines(&errored), state1.latest_baseline).turn_done);

        // Malformed non-array tool_calls fails closed: NOT done.
        let mut malformed_tools = turn2.clone();
        malformed_tools.push(
            json!({"step_index":8, "type":"PLANNER_RESPONSE", "status":"DONE",
            "content":"Weird", "tool_calls":"run_command"}),
        );
        assert!(!parse_session_turn(&lines(&malformed_tools), state1.latest_baseline).turn_done);

        // Terminal PLANNER_RESPONSE with status: DONE and tool_calls: [] -> settled!
        turn2.push(
            json!({"step_index":8, "type":"PLANNER_RESPONSE", "status":"DONE",
            "input_tokens":300, "cache_read_tokens":150, "output_tokens":50,
            "reasoning_output_tokens":20, "content":"All tests pass.", "tool_calls":[]}),
        );
        let settled = parse_session_turn(&lines(&turn2), state1.latest_baseline);
        assert!(settled.turn_done);
        assert!(settled.has_turn_usage);

        // A subsequent SYSTEM_MESSAGE or USER_INPUT invalidates DONE until a new planner turn finishes.
        let mut with_followup = turn2.clone();
        with_followup.push(json!({"step_index":9, "type":"SYSTEM_MESSAGE", "status":"DONE", "content":"subagent done"}));
        assert!(!parse_session_turn(&lines(&with_followup), state1.latest_baseline).turn_done);

        // Step-count baseline also works when steps omit `step_index`.
        let no_index = vec![
            json!({"type":"USER_INPUT", "status":"DONE", "content":"hi"}),
            json!({"type":"PLANNER_RESPONSE", "status":"DONE", "content":"done", "tool_calls":[]}),
        ];
        let base = parse_session_turn(&lines(&no_index), TranscriptBaseline::default());
        assert!(base.turn_done);
        assert!(!parse_session_turn(&lines(&no_index), base.latest_baseline).turn_done);
    }

    #[test]
    fn session_turn_aggregates_cumulative_and_last_step_token_usage() {
        let steps = vec![
            json!({"step_index":0, "type":"USER_INPUT", "status":"DONE", "content":"go"}),
            json!({"step_index":1, "type":"PLANNER_RESPONSE", "status":"DONE",
                "input_tokens":100, "cache_read_tokens":20, "output_tokens":30,
                "reasoning_output_tokens":10, "tool_calls":[{"name":"read_file"}]}),
            json!({"step_index":2, "type":"GENERIC", "status":"DONE", "content":"file contents"}),
            json!({"step_index":3, "type":"PLANNER_RESPONSE", "status":"DONE",
                "input_tokens":250, "cache_read_tokens":120, "output_tokens":50,
                "reasoning_output_tokens":15, "content":"Summary.", "tool_calls":[]}),
        ];
        let state = parse_session_turn(&lines(&steps), TranscriptBaseline::default());
        assert!(state.turn_done);
        assert!(state.has_turn_usage);
        let usage = state.usage.expect("usage snapshot");
        assert_eq!(usage.used_tokens, 300);
        assert_eq!(usage.total_processed_tokens, Some(430));
        assert_eq!(usage.input_tokens, Some(350));
        assert_eq!(usage.cached_input_tokens, Some(140));
        assert_eq!(usage.output_tokens, Some(80));
        assert_eq!(usage.reasoning_output_tokens, Some(25));
        assert_eq!(usage.last_used_tokens, Some(300));
        assert_eq!(usage.last_input_tokens, Some(250));
        assert_eq!(usage.last_cached_input_tokens, Some(120));
        assert_eq!(usage.last_output_tokens, Some(50));
        assert_eq!(usage.last_reasoning_output_tokens, Some(15));
        // Valid wire serialization under contract safe_u64 limits.
        let encoded = serde_json::to_value(&usage).expect("serializes cleanly");
        let decoded: goat2_contracts::ThreadTokenUsageSnapshot =
            serde_json::from_value(encoded).expect("round-trips cleanly");
        assert_eq!(decoded, usage);

        // Zero-token transcript yields no usage snapshot.
        let zero = parse_session_turn(
            &lines(&[
                json!({"type":"PLANNER_RESPONSE", "status":"DONE", "content":"ok", "tool_calls":[]}),
            ]),
            TranscriptBaseline::default(),
        );
        assert!(zero.turn_done);
        assert!(!zero.has_turn_usage);
        assert_eq!(zero.usage, None);
    }

    /// Live bot audit 2026-12-07: an Antigravity bot at 192,757 tokens reported no context
    /// window, so neither the fast tier's 60% guard nor the bot's context budget could see it.
    #[test]
    fn session_turn_usage_carries_the_models_context_window() {
        let step = |model: &str| {
            vec![
                json!({"step_index":0, "type":"USER_INPUT", "status":"DONE", "content":"go"}),
                json!({"step_index":1, "type":"PLANNER_RESPONSE", "status":"DONE", "model": model,
                    "input_tokens":192_000, "cache_read_tokens":0, "output_tokens":757,
                    "content":"ok", "tool_calls":[]}),
            ]
        };
        for (model, max, compact) in [
            ("gemini-4-hydrogen", Some(1_048_576), None),
            ("gemini-4-neon-high", Some(524_288), None),
            ("claude-opus-5-5", Some(1_000_000), Some(256_000)),
            ("some-future-model", None, None),
        ] {
            let state = parse_session_turn(&lines(&step(model)), TranscriptBaseline::default());
            let usage = state.usage.expect("usage snapshot");
            assert_eq!(usage.used_tokens, 192_757, "{model}");
            assert_eq!(usage.max_tokens, max, "{model}");
            assert_eq!(usage.auto_compact_threshold, compact, "{model}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn inspect_session_turn_refuses_symlink_escape_and_non_uuid() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        let logs = profile.join(format!(
            "antigravity-acp/brain/{CHILD}/.system_generated/logs"
        ));
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("transcript.jsonl"), lines(&run())).unwrap();

        let ok = inspect_session_turn(&profile, CHILD, TranscriptBaseline::default())
            .expect("valid uuid inside profile");
        assert!(ok.turn_done);
        assert!(ok.usage.is_some());

        for bad in [
            "../escape",
            "not-a-uuid",
            "",
            &format!("{CHILD}/../{CHILD}"),
        ] {
            assert_eq!(
                inspect_session_turn(&profile, bad, TranscriptBaseline::default()),
                None,
                "{bad}"
            );
        }
        assert_eq!(
            inspect_session_turn(Path::new(""), CHILD, TranscriptBaseline::default()),
            None
        );

        let escaped = "3bd56ad6-8454-440f-8cd8-e7a90e0bc654";
        let outside = dir.path().join("outside.jsonl");
        std::fs::write(&outside, lines(&run())).unwrap();
        let link_dir = profile.join(format!(
            "antigravity-acp/brain/{escaped}/.system_generated/logs"
        ));
        std::fs::create_dir_all(&link_dir).unwrap();
        std::os::unix::fs::symlink(&outside, link_dir.join("transcript.jsonl")).unwrap();
        assert_eq!(
            inspect_session_turn(&profile, escaped, TranscriptBaseline::default()),
            None
        );
    }

    #[test]
    fn strips_antigravity_timestamp_header_from_tool_outputs() {
        let transcript = parse_transcript(&lines(&[json!({
            "step_index": 2,
            "type": "GENERIC",
            "status": "DONE",
            "created_at": "2026-12-09T11:48:36Z",
            "content": "Created At: 2026-12-09T20:48:36+09:00\nCompleted At: 2026-12-09T20:48:38+09:00\nShowing lines 1-63 of 63\n1: # Title"
        })]));
        assert_eq!(
            transcript.steps[0].text.as_deref(),
            Some("Showing lines 1-63 of 63\n1: # Title")
        );
    }

    #[cfg(unix)]
    #[test]
    fn find_child_session_by_role_prefers_alive_and_newest_and_blocks_escapes() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        let parent = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        let older_done = "11111111-2222-3333-4444-555555555555";
        let alive_child = "22222222-3333-4444-5555-666666666666";
        let subagents_dir = profile.join(format!(
            "antigravity-acp/brain/{parent}/.system_generated/subagents"
        ));
        std::fs::create_dir_all(&subagents_dir).unwrap();
        std::fs::write(
            subagents_dir.join(format!("{older_done}.json")),
            json!({
                "conversationId": older_done,
                "subagentDescriptor": {"typeName": "research", "role": "A-Gate Plan Auditor"},
                "state": "SUBAGENT_STATE_COMPLETED",
                "spawnStepIndex": 150
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            subagents_dir.join(format!("{alive_child}.json")),
            json!({
                "conversationId": alive_child,
                "subagentDescriptor": {"typeName": "research", "role": "A-Gate Plan Auditor"},
                "state": "SUBAGENT_STATE_ALIVE",
                "spawnStepIndex": 110
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            find_child_session_by_role(&profile, parent, "A-Gate Plan Auditor").as_deref(),
            Some(alive_child)
        );
        assert_eq!(
            find_child_session_by_role(&profile, "../bad", "A-Gate Plan Auditor"),
            None
        );
        // Symlinked descriptor outside profile is ignored.
        let outside = dir.path().join("escape.json");
        std::fs::write(
            &outside,
            json!({
                "conversationId": "99999999-2222-3333-4444-555555555555",
                "subagentDescriptor": {"role": "Other"},
                "state": "SUBAGENT_STATE_ALIVE",
                "spawnStepIndex": 999
            })
            .to_string(),
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside, subagents_dir.join("escape.json")).unwrap();
        assert_eq!(find_child_session_by_role(&profile, parent, "Other"), None);
    }
    #[test]
    fn a_child_is_idle_only_when_its_last_complete_step_is_a_done_answer_without_tools() {
        let scrub = |text: &str| text.replace("tok-secret", "[token]");
        let lines = |steps: &[Value]| {
            steps
                .iter()
                .map(|s| format!("{s}\n"))
                .collect::<String>()
                .into_bytes()
        };
        let input =
            json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "audit"});
        let answer = json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Report sent (tok-secret).", "tool_calls": []});
        let calling = json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Reading.", "tool_calls": [{"name": "view_file"}]});
        let output =
            json!({"step_index": 2, "type": "GENERIC", "status": "DONE", "content": "file"});
        let idle = parse_child_idle(
            &lines(&[
                input.clone(),
                calling.clone(),
                output.clone(),
                answer.clone(),
            ]),
            100,
            &scrub,
        )
        .expect("idle");
        // The answer's line starts after the three lines before it, counted from the tail's start.
        let before = lines(&[input.clone(), calling.clone(), output.clone()]).len() as u64;
        assert_eq!(idle.step_offset, 100 + before);
        assert_eq!(
            idle.final_response.as_deref(),
            Some("Report sent ([token]).")
        );
        // tool_calls absent counts as none.
        let mut bare = answer.clone();
        bare.as_object_mut().unwrap().remove("tool_calls");
        assert!(parse_child_idle(&lines(&[bare]), 0, &scrub).is_some());
        // Still working: a response that calls tools, a tool's output, a response still streaming.
        assert_eq!(
            parse_child_idle(&lines(&[input.clone(), calling]), 0, &scrub),
            None
        );
        assert_eq!(
            parse_child_idle(&lines(&[input.clone(), output]), 0, &scrub),
            None
        );
        let mut running = answer.clone();
        running["status"] = json!("RUNNING");
        assert_eq!(parse_child_idle(&lines(&[running]), 0, &scrub), None);
        // A last line still being written is not read as the previous one.
        let mut partial = lines(&[input.clone(), answer.clone()]);
        partial.extend_from_slice(br#"{"step_index": 4, "type": "USER_IN"#);
        assert_eq!(parse_child_idle(&partial, 0, &scrub), None);
        // A tail that is one line which began before it cannot be trusted.
        assert_eq!(
            parse_child_idle(&lines(std::slice::from_ref(&answer)), 1, &scrub),
            None
        );
        assert!(parse_child_idle(&lines(&[input, answer]), 1, &scrub).is_some());
        assert_eq!(parse_child_idle(b"", 0, &scrub), None);
    }

    #[cfg(unix)]
    #[test]
    fn child_idle_reads_only_a_uuid_transcript_inside_the_profile() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        let logs = profile.join(format!(
            "antigravity-acp/brain/{CHILD}/.system_generated/logs"
        ));
        std::fs::create_dir_all(&logs).unwrap();
        let done = json!({"type": "PLANNER_RESPONSE", "status": "DONE", "content": "done", "tool_calls": []});
        std::fs::write(logs.join("transcript.jsonl"), format!("{done}\n")).unwrap();
        let keep = |text: &str| text.to_owned();
        assert!(child_idle(&profile, CHILD, &keep).is_some());
        assert!(child_idle(&profile, &CHILD.to_ascii_uppercase(), &keep).is_some());
        assert_eq!(child_idle(&profile, "../escape", &keep), None);
        // The record's length for a wake floor: its size, 0 before the child wrote one, None when
        // it cannot be told.
        let len = std::fs::metadata(logs.join("transcript.jsonl"))
            .unwrap()
            .len();
        assert_eq!(child_record_len(&profile, CHILD), Some(len));
        assert_eq!(
            child_record_len(&profile, "1bd56ad6-8454-440f-8cd8-000000000000"),
            Some(0)
        );
        assert_eq!(child_record_len(&profile, "../escape"), None);
        assert_eq!(child_record_len(Path::new(""), CHILD), None);
        assert_eq!(
            child_idle(&profile, "1bd56ad6-8454-440f-8cd8-000000000000", &keep),
            None
        );
    }

    /// A step's empty `error` value is a step without an error, and a line the reader catches
    /// mid-write is skipped: neither makes a step show as failed.
    #[test]
    fn empty_error_values_and_cut_off_lines_never_mark_a_step_failed() {
        let mut bytes = Vec::new();
        for error in [
            json!(""),
            json!({}),
            json!([]),
            json!(0),
            json!(false),
            json!(null),
        ] {
            let step =
                json!({"type": "GENERIC", "status": "DONE", "content": "ok", "error": error});
            bytes.extend_from_slice(format!("{step}\n").as_bytes());
        }
        for step in [
            json!({"type": "GENERIC", "status": "DONE", "content": "boom", "error": "exit status 1"}),
            json!({"type": "GENERIC", "status": "DONE", "content": "boom", "error": {"code": 2}}),
            json!({"type": "GENERIC", "status": "ERROR", "content": "failed"}),
        ] {
            bytes.extend_from_slice(format!("{step}\n").as_bytes());
        }
        bytes.extend_from_slice(br#"{"type": "GENERIC", "status": "ERR"#);
        let errors: Vec<bool> = parse_transcript(&bytes)
            .steps
            .iter()
            .map(|step| step.error)
            .collect();
        assert_eq!(
            errors,
            [false, false, false, false, false, false, true, true, true]
        );
    }

    /// agy marks a child its parent stopped in the parent's record of it; only a whole record of
    /// this child inside the profile that says `SUBAGENT_STATE_KILLED` counts.
    #[cfg(unix)]
    #[test]
    fn a_child_is_killed_only_when_its_whole_record_says_so() {
        const PARENT: &str = "4bd56ad6-8454-440f-8cd8-e7a90e0bc654";
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        let records = profile.join(format!(
            "antigravity-acp/brain/{PARENT}/.system_generated/subagents"
        ));
        std::fs::create_dir_all(&records).unwrap();
        let record = records.join(format!("{CHILD}.json"));
        let write = |value: &str| std::fs::write(&record, value).unwrap();
        assert!(!child_killed(&profile, PARENT, CHILD), "no record yet");
        write(&json!({"conversationId": CHILD, "state": "SUBAGENT_STATE_ALIVE"}).to_string());
        assert!(!child_killed(&profile, PARENT, CHILD));
        let killed = json!({"conversationId": CHILD, "state": "SUBAGENT_STATE_KILLED"}).to_string();
        write(&killed[..killed.len() - 3]);
        assert!(
            !child_killed(&profile, PARENT, CHILD),
            "a record caught mid-write proves nothing"
        );
        write(&killed);
        assert!(child_killed(&profile, PARENT, CHILD));
        assert!(child_killed(
            &profile,
            &PARENT.to_ascii_uppercase(),
            &CHILD.to_ascii_uppercase()
        ));
        write(
            &json!({"conversationId": "1bd56ad6-8454-440f-8cd8-000000000000", "state": "SUBAGENT_STATE_KILLED"})
                .to_string(),
        );
        assert!(
            !child_killed(&profile, PARENT, CHILD),
            "a record of another conversation"
        );
        write(&json!({"state": "SUBAGENT_STATE_KILLED"}).to_string());
        assert!(child_killed(&profile, PARENT, CHILD));
        assert!(!child_killed(&profile, "../escape", CHILD));
        assert!(!child_killed(Path::new(""), PARENT, CHILD));
        std::fs::remove_file(&record).unwrap();
        let outside = dir.path().join("outside.json");
        std::fs::write(&outside, &killed).unwrap();
        std::os::unix::fs::symlink(&outside, &record).unwrap();
        assert!(
            !child_killed(&profile, PARENT, CHILD),
            "a record linked out of the profile is not read"
        );
        // Not even a link to a whole killed record inside the profile: the record is opened
        // without following a link at its name.
        std::fs::remove_file(&record).unwrap();
        let inside = records.join("elsewhere.json");
        std::fs::write(&inside, &killed).unwrap();
        std::os::unix::fs::symlink(&inside, &record).unwrap();
        assert!(
            !child_killed(&profile, PARENT, CHILD),
            "a record that is a link is not read"
        );
        // A folder in place of the record is not one.
        std::fs::remove_file(&record).unwrap();
        std::fs::create_dir(&record).unwrap();
        assert!(!child_killed(&profile, PARENT, CHILD));
    }

    /// A FIFO in place of the record never blocks the reading thread (it would wait for a writer
    /// before the regular-file check ran): it is refused at once.
    #[cfg(unix)]
    #[test]
    fn a_fifo_in_place_of_a_childs_record_never_blocks_the_reader() {
        use std::os::unix::fs::OpenOptionsExt;
        const PARENT: &str = "4bd56ad6-8454-440f-8cd8-e7a90e0bc654";
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        let records = profile.join(format!(
            "antigravity-acp/brain/{PARENT}/.system_generated/subagents"
        ));
        std::fs::create_dir_all(&records).unwrap();
        let record = records.join(format!("{CHILD}.json"));
        let made = std::process::Command::new("mkfifo")
            .arg(&record)
            .status()
            .expect("mkfifo runs");
        assert!(made.success());
        let (answer_tx, answer_rx) = std::sync::mpsc::channel();
        let reader_profile = profile.clone();
        let reader = std::thread::spawn(move || {
            let _ = answer_tx.send(child_killed(&reader_profile, PARENT, CHILD));
        });
        let answer = answer_rx.recv_timeout(Duration::from_secs(5));
        if answer.is_ok() {
            reader.join().unwrap();
        } else {
            // Let a blocked reader's open return (a writer opened the FIFO) so its thread ends.
            let _ = std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&record);
        }
        assert_eq!(answer, Ok(false), "a FIFO record blocked the reader");
    }
}
