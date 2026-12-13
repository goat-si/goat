//! Privacy-first, host-assembled Problem Report bundle and multi-pass redactor.
//!
//! Builds a copyable/downloadable diagnostics + optional thread outline + optional redacted
//! transcript bundle strictly on the host (never trusting client-supplied transcripts or
//! diagnostics blobs). Performs two-pass scrubbing across both JSON string values and object
//! keys using exact host private literals, `goat2-secret-redaction` diagnostic rules, and
//! linear-time (ReDoS-free) scanners for OS home paths, emails, and `http(s)` URL query/fragment
//! parameters.

use std::collections::{BTreeMap, HashSet};

use chrono::Utc;
use goat2_contracts::{LogEvent, LogLine, TurnItemBody, TurnItemStatus};
use goat2_secret_redaction::{FieldAttributes, is_sensitive_field, redact_diagnostic};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

/// Schema version for exported problem-report bundles.
pub const PROBLEM_REPORT_SCHEMA_VERSION: u32 = 1;
/// Maximum allowed byte length of the user's plain-language summary.
pub const MAX_SUMMARY_BYTES: usize = 8 * 1024;
/// Maximum allowed byte length of an optional thread ID parameter.
pub const MAX_THREAD_ID_BYTES: usize = 128;
/// Maximum raw transcript bytes read before scrubbing (bounds work per request).
pub const MAX_RAW_TRANSCRIPT_BYTES: usize = 128 * 1024;
/// Maximum scrubbed transcript bytes emitted in the bundle (24 KiB).
pub const MAX_TRANSCRIPT_BYTES: usize = 24 * 1024;
/// Maximum Unicode scalar values kept per transcript turn.
pub const MAX_TRANSCRIPT_TURN_CHARS: usize = 1_200;
/// Maximum HTTP request body size for `POST /diagnostics/problem-report`.
pub const MAX_PROBLEM_REPORT_BODY_BYTES: usize = 64 * 1024;
/// Minimum length of a private literal needle (shorter literals risk mangling normal words).
const MIN_PRIVATE_LITERAL_LEN: usize = 4;

const REDACTED_SECRET: &str = "[REDACTED]";
const REDACTED_PRIVATE: &str = "[REDACTED_PRIVATE]";
const REDACTED_PATH: &str = "[REDACTED_PATH]";
const REDACTED_EMAIL: &str = "[REDACTED_EMAIL]";
const REDACTED_URL_PARAMS: &str = "?[REDACTED_QUERY]";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemReportCategory {
    Broken,
    Confusing,
    MissingFeature,
    WrongDocs,
    Other,
}

impl ProblemReportCategory {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Broken => "Something broke",
            Self::Confusing => "Confusing",
            Self::MissingFeature => "Missing feature",
            Self::WrongDocs => "Wrong docs",
            Self::Other => "Other",
        }
    }
}

fn default_true() -> bool {
    true
}

/// Strict HTTP request payload for `POST /diagnostics/problem-report`.
/// Rejects unknown fields (including any client-supplied transcript or diagnostics blob).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProblemReportRequest {
    pub category: ProblemReportCategory,
    pub summary: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default = "default_true")]
    pub include_diagnostics: bool,
    #[serde(default = "default_true")]
    pub include_thread_outline: bool,
    #[serde(default)]
    pub include_redacted_transcript: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProblemReportValidationError {
    SummaryTooLong { max_bytes: usize },
    InvalidThreadId,
}

impl std::fmt::Display for ProblemReportValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SummaryTooLong { max_bytes } => {
                write!(f, "summary exceeds maximum length of {max_bytes} bytes")
            }
            Self::InvalidThreadId => write!(f, "invalid threadId"),
        }
    }
}

impl ProblemReportRequest {
    pub fn validate(&self) -> Result<(), ProblemReportValidationError> {
        if self.summary.len() > MAX_SUMMARY_BYTES {
            return Err(ProblemReportValidationError::SummaryTooLong {
                max_bytes: MAX_SUMMARY_BYTES,
            });
        }
        if let Some(tid) = &self.thread_id {
            let trimmed = tid.trim();
            if trimmed.is_empty()
                || trimmed.len() > MAX_THREAD_ID_BYTES
                || trimmed.contains('/')
                || trimmed.contains('\\')
                || trimmed.chars().any(char::is_control)
            {
                return Err(ProblemReportValidationError::InvalidThreadId);
            }
        }
        Ok(())
    }
}

/// Host-collected private literals scrubbed before secret regexes run.
#[derive(Debug, Clone, Default)]
pub struct PrivateLiterals {
    pub paths: Vec<String>,
    pub identifiers: Vec<String>,
}

/// Structural outline of a thread (zero message prose).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadOutline {
    pub thread_kind: String,
    pub turn_count: usize,
    pub user_message_count: usize,
    pub assistant_message_count: usize,
    pub tool_outcomes: Vec<ToolOutcomeSummary>,
    pub recent_stop_reasons: Vec<String>,
    /// Classes of abnormal exits named by [recent_stop_reasons].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crash_classes: Vec<crate::crash_class::CrashClass>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolOutcomeSummary {
    pub tool: String,
    pub succeeded: usize,
    pub failed: usize,
}

/// One raw transcript turn collected by the host before redaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawTranscriptTurn {
    pub role: String,
    pub seq: u64,
    pub text: String,
}

/// One redacted transcript turn emitted in the bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactedTranscriptTurn {
    pub role: String,
    pub seq: u64,
    pub text: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactedTranscript {
    pub turns: Vec<RedactedTranscriptTurn>,
    pub omitted_older_turns: usize,
    pub truncated: bool,
    pub total_bytes: usize,
}

/// Counts-only redaction summary (never carries raw values or snippets).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactionSummary {
    pub total_redactions: usize,
    pub secrets: usize,
    pub paths: usize,
    pub emails: usize,
    pub urls: usize,
    pub private_context: usize,
}

impl RedactionSummary {
    fn recompute_total(&mut self) {
        self.total_redactions =
            self.secrets + self.paths + self.emails + self.urls + self.private_context;
    }
}

/// Complete host-assembled input to [build_problem_report].
#[derive(Debug, Clone)]
pub struct ProblemReportInput {
    pub request: ProblemReportRequest,
    pub diagnostics: Option<Value>,
    pub thread_outline: Option<ThreadOutline>,
    pub transcript_turns: Vec<RawTranscriptTurn>,
    pub private_literals: PrivateLiterals,
}

/// Final response payload returned by `POST /diagnostics/problem-report`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProblemReportBundle {
    pub schema_version: u32,
    pub report_id: String,
    pub created_at: String,
    pub category: ProblemReportCategory,
    pub summary: String,
    pub redaction_summary: RedactionSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_outline: Option<ThreadOutline>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript: Option<RedactedTranscript>,
    pub markdown_summary: String,
}

struct Scrubber {
    path_needles: Vec<String>,
    id_needles: Vec<String>,
}

impl Scrubber {
    fn new(literals: &PrivateLiterals) -> Self {
        let mut path_set = HashSet::new();
        for raw in &literals.paths {
            let trimmed = raw.trim().trim_end_matches(['/', '\\']);
            for variant in path_variants(trimmed) {
                if valid_needle(&variant) {
                    path_set.insert(variant);
                }
            }
        }
        let mut path_needles: Vec<String> = path_set.into_iter().collect();
        path_needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));

        let mut id_set = HashSet::new();
        for raw in &literals.identifiers {
            let trimmed = raw.trim();
            if valid_needle(trimmed) && !path_needles.iter().any(|p| p == trimmed) {
                id_set.insert(trimmed.to_owned());
            }
        }
        let mut id_needles: Vec<String> = id_set.into_iter().collect();
        id_needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));

        Self {
            path_needles,
            id_needles,
        }
    }

    fn scrub_text(&self, input: &str, counts: &mut RedactionSummary) -> String {
        // 1. Exact private literals (paths with both '/' and '\' variants, then identifiers).
        let mut text = input.to_owned();
        for needle in &self.path_needles {
            let replaced = replace_exact(&text, needle, REDACTED_PATH);
            if replaced.1 > 0 {
                counts.private_context += replaced.1;
                text = replaced.0;
            }
        }
        for needle in &self.id_needles {
            let replaced = replace_exact(&text, needle, REDACTED_PRIVATE);
            if replaced.1 > 0 {
                counts.private_context += replaced.1;
                text = replaced.0;
            }
        }
        // 2. Shared secret-redaction ruleset (diagnostic profile).
        let secret_scrubbed = redact_diagnostic(&text);
        if secret_scrubbed != text {
            counts.secrets += 1;
            text = secret_scrubbed;
        }
        // 3. Linear-time http(s) URL query/fragment scrubber.
        let (url_scrubbed, url_hits) = scrub_http_url_queries(&text);
        if url_hits > 0 {
            counts.urls += url_hits;
            text = url_scrubbed;
        }
        // 4. Linear-time email scrubber.
        let (email_scrubbed, email_hits) = scrub_emails(&text);
        if email_hits > 0 {
            counts.emails += email_hits;
            text = email_scrubbed;
        }
        // 5. Linear-time OS home path scrubber (/Users/<x>, /home/<x>, C:\Users\<x>).
        let (path_scrubbed, path_hits) = scrub_os_home_paths(&text);
        if path_hits > 0 {
            counts.paths += path_hits;
            text = path_scrubbed;
        }
        text
    }

    fn scrub_json(&self, value: Value, counts: &mut RedactionSummary) -> Value {
        match value {
            Value::Null | Value::Bool(_) | Value::Number(_) => value,
            Value::String(s) => Value::String(self.scrub_text(&s, counts)),
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|item| self.scrub_json(item, counts))
                    .collect(),
            ),
            Value::Object(map) => {
                let mut out = Map::with_capacity(map.len());
                for (raw_key, raw_val) in map {
                    let sensitive = is_sensitive_field(&FieldAttributes {
                        name: Some(raw_key.clone()),
                        ..Default::default()
                    });
                    let clean_key = self.scrub_text(&raw_key, counts);
                    let clean_val = if sensitive {
                        counts.secrets += 1;
                        Value::String(REDACTED_SECRET.to_owned())
                    } else {
                        self.scrub_json(raw_val, counts)
                    };
                    out.insert(clean_key, clean_val);
                }
                Value::Object(out)
            }
        }
    }
}

fn valid_needle(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.chars().count() < MIN_PRIVATE_LITERAL_LEN {
        return false;
    }
    if trimmed == "/" || trimmed == "\\" || trimmed.chars().all(|c| c == '/' || c == '\\') {
        return false;
    }
    true
}

fn path_variants(path: &str) -> Vec<String> {
    if path.is_empty() {
        return Vec::new();
    }
    let mut out = vec![path.to_owned()];
    if path.contains('/') {
        let win = path.replace('/', "\\");
        if win != path {
            out.push(win);
        }
    }
    if path.contains('\\') {
        let posix = path.replace('\\', "/");
        if posix != path {
            out.push(posix);
        }
    }
    out
}

fn replace_exact(haystack: &str, needle: &str, replacement: &str) -> (String, usize) {
    if needle.is_empty() || !haystack.contains(needle) {
        return (haystack.to_owned(), 0);
    }
    let mut out = String::with_capacity(haystack.len());
    let mut count = 0usize;
    let mut rest = haystack;
    while let Some(idx) = rest.find(needle) {
        out.push_str(&rest[..idx]);
        out.push_str(replacement);
        count += 1;
        rest = &rest[idx + needle.len()..];
    }
    out.push_str(rest);
    (out, count)
}

fn is_url_terminating(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(
            b,
            b'"' | b'\'' | b'<' | b'>' | b')' | b']' | b'}' | b'`' | b','
        )
}

/// Linear-time scrubber stripping `userinfo@` and `?…` / `#…` from `http://` and `https://` URLs.
fn scrub_http_url_queries(input: &str) -> (String, usize) {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut hits = 0usize;
    while i < bytes.len() {
        let rest = &input[i..];
        let scheme_len = if rest
            .as_bytes()
            .get(..8)
            .is_some_and(|b| b.eq_ignore_ascii_case(b"https://"))
        {
            Some(8)
        } else if rest
            .as_bytes()
            .get(..7)
            .is_some_and(|b| b.eq_ignore_ascii_case(b"http://"))
        {
            Some(7)
        } else {
            None
        };
        if let Some(slen) = scheme_len {
            let auth_start = i + slen;
            let mut end = auth_start;
            let mut auth_end = None;
            let mut at_pos = None;
            let mut query_pos = None;
            while end < bytes.len() && !is_url_terminating(bytes[end]) {
                let b = bytes[end];
                if auth_end.is_none() {
                    if b == b'/' || b == b'?' || b == b'#' {
                        auth_end = Some(end);
                    } else if b == b'@' {
                        at_pos = Some(end);
                    }
                }
                if query_pos.is_none() && (b == b'?' || b == b'#') {
                    query_pos = Some(end);
                }
                end += 1;
            }
            let body_start = if let Some(apos) = at_pos {
                let userinfo = &input[auth_start..apos];
                if userinfo != "[REDACTED]" {
                    out.push_str(&input[i..auth_start]);
                    out.push_str("[REDACTED]@");
                    hits += 1;
                    apos + 1
                } else {
                    i
                }
            } else {
                i
            };
            if let Some(qpos) = query_pos {
                let tail = &input[qpos..end];
                if tail != REDACTED_URL_PARAMS {
                    out.push_str(&input[body_start..qpos]);
                    out.push_str(REDACTED_URL_PARAMS);
                    hits += 1;
                    i = end;
                    continue;
                }
            }
            out.push_str(&input[body_start..end]);
            i = end;
            continue;
        }
        let ch = rest.chars().next().expect("non-empty slice");
        out.push(ch);
        i += ch.len_utf8();
    }
    (out, hits)
}

fn is_email_local_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-')
}

fn is_email_domain_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')
}

/// Linear-time email address scrubber.
fn scrub_emails(input: &str) -> (String, usize) {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut last_copied = 0usize;
    let mut i = 0usize;
    let mut hits = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            let mut l = i;
            while l > last_copied && is_email_local_byte(bytes[l - 1]) {
                l -= 1;
            }
            let mut r = i + 1;
            while r < bytes.len() && is_email_domain_byte(bytes[r]) {
                r += 1;
            }
            while r > i + 1 && bytes[r - 1] == b'.' {
                r -= 1;
            }
            let local = &input[l..i];
            let domain = &input[i + 1..r];
            let valid_domain = domain.contains('.')
                && !domain.starts_with('.')
                && domain.rsplit_once('.').is_some_and(|(_, tld)| {
                    tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic())
                });
            if !local.is_empty() && valid_domain {
                out.push_str(&input[last_copied..l]);
                out.push_str(REDACTED_EMAIL);
                hits += 1;
                last_copied = r;
                i = r;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&input[last_copied..]);
    (out, hits)
}

fn is_path_segment_byte(b: u8) -> bool {
    !b.is_ascii_whitespace()
        && !matches!(
            b,
            b'/' | b'\\'
                | b'"'
                | b'\''
                | b'`'
                | b'<'
                | b'>'
                | b')'
                | b']'
                | b'}'
                | b','
                | b';'
                | b':'
        )
}

/// Linear-time scrubber for OS user home prefixes (`/Users/<name>`, `/home/<name>`,
/// `C:\Users\<name>`, `C:/Users/<name>`).
fn scrub_os_home_paths(input: &str) -> (String, usize) {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut hits = 0usize;
    while i < bytes.len() {
        let rest = &input[i..];
        let prefix_len = if rest.starts_with("/Users/") {
            Some(7)
        } else if rest.starts_with("/home/") {
            Some(6)
        } else if rest.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && rest
                .as_bytes()
                .get(1..9)
                .is_some_and(|b| b == b":\\Users\\" || b == b":/Users/")
        {
            Some(9)
        } else {
            None
        };
        if let Some(plen) = prefix_len {
            let start_user = i + plen;
            let mut end_user = start_user;
            while end_user < bytes.len() && is_path_segment_byte(bytes[end_user]) {
                end_user += 1;
            }
            if end_user > start_user && &input[start_user..end_user] != "[REDACTED_USER]" {
                out.push_str(REDACTED_PATH);
                hits += 1;
                i = end_user;
                continue;
            }
        }
        let ch = rest.chars().next().expect("non-empty slice");
        out.push(ch);
        i += ch.len_utf8();
    }
    (out, hits)
}

fn truncate_chars(text: &str, max_chars: usize) -> (String, bool) {
    for (count, (idx, _)) in text.char_indices().enumerate() {
        if count == max_chars {
            return (format!("{}…", &text[..idx]), true);
        }
    }
    (text.to_owned(), false)
}

fn truncate_bytes_char_boundary(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_owned(), false);
    }
    let mut cut = max_bytes;
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    (text[..cut].to_owned(), true)
}

/// Extracts a privacy-safe structural [ThreadOutline] (zero prose) and bounded raw transcript
/// turns (capped at [MAX_RAW_TRANSCRIPT_BYTES] before any regex runs) from a single bounded page
/// of thread log lines.
pub fn extract_thread_report_data(
    thread_kind: &str,
    lines: &[LogLine],
) -> (ThreadOutline, Vec<RawTranscriptTurn>) {
    let mut turn_count = 0usize;
    let mut user_message_count = 0usize;
    let mut assistant_message_count = 0usize;
    let mut tool_counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut recent_stop_reasons: Vec<String> = Vec::new();
    let mut raw_turns: Vec<RawTranscriptTurn> = Vec::new();

    for line in lines {
        match &line.event {
            LogEvent::RunStarted(_) => {
                turn_count += 1;
            }
            LogEvent::RunFinished(done) => {
                let label = done.outcome.as_str().to_owned();
                recent_stop_reasons.push(label);
                if recent_stop_reasons.len() > 10 {
                    recent_stop_reasons.remove(0);
                }
            }
            LogEvent::InputAccepted(input)
                if input.from.is_human() && !input.text.trim().is_empty() =>
            {
                user_message_count += 1;
                raw_turns.push(RawTranscriptTurn {
                    role: "user".into(),
                    seq: line.seq,
                    text: input.text.clone(),
                });
            }
            LogEvent::UserNotified(note) if !note.text.trim().is_empty() => {
                assistant_message_count += 1;
                raw_turns.push(RawTranscriptTurn {
                    role: "assistant".into(),
                    seq: line.seq,
                    text: note.text.clone(),
                });
            }
            LogEvent::ItemCompleted(done) => match &done.item.body {
                TurnItemBody::AssistantMessage { text, .. }
                    if done.item.parent_item_id.is_none() && !text.trim().is_empty() =>
                {
                    assistant_message_count += 1;
                    raw_turns.push(RawTranscriptTurn {
                        role: "assistant".into(),
                        seq: line.seq,
                        text: text.clone(),
                    });
                }
                TurnItemBody::DynamicTool {
                    tool_name, input, ..
                } => {
                    let name = input
                        .get("path")
                        .and_then(Value::as_str)
                        .or(tool_name.as_deref())
                        .unwrap_or("tool")
                        .to_owned();
                    let entry = tool_counts.entry(name).or_insert((0, 0));
                    if done.item.status == TurnItemStatus::Failed {
                        entry.1 += 1;
                    } else {
                        entry.0 += 1;
                    }
                }
                TurnItemBody::CommandExecution { .. } => {
                    let entry = tool_counts.entry("command".into()).or_insert((0, 0));
                    if done.item.status == TurnItemStatus::Failed {
                        entry.1 += 1;
                    } else {
                        entry.0 += 1;
                    }
                }
                TurnItemBody::FileChange { .. } => {
                    let entry = tool_counts.entry("file_change".into()).or_insert((0, 0));
                    if done.item.status == TurnItemStatus::Failed {
                        entry.1 += 1;
                    } else {
                        entry.0 += 1;
                    }
                }
                TurnItemBody::WebSearch { .. } => {
                    let entry = tool_counts.entry("web_search".into()).or_insert((0, 0));
                    if done.item.status == TurnItemStatus::Failed {
                        entry.1 += 1;
                    } else {
                        entry.0 += 1;
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    // Bound raw transcript bytes before any redaction regex runs (keep newest turns).
    let mut kept_rev = Vec::new();
    let mut raw_bytes = 0usize;
    for turn in raw_turns.into_iter().rev() {
        let remaining = MAX_RAW_TRANSCRIPT_BYTES.saturating_sub(raw_bytes);
        if remaining == 0 {
            break;
        }
        let (bounded_text, _) = truncate_bytes_char_boundary(&turn.text, remaining);
        raw_bytes += bounded_text.len();
        kept_rev.push(RawTranscriptTurn {
            role: turn.role,
            seq: turn.seq,
            text: bounded_text,
        });
    }
    kept_rev.reverse();

    let tool_outcomes = tool_counts
        .into_iter()
        .map(|(tool, (succeeded, failed))| ToolOutcomeSummary {
            tool,
            succeeded,
            failed,
        })
        .collect();

    let crash_classes = recent_stop_reasons
        .iter()
        .filter_map(|reason| crate::crash_class::classify_crash(reason))
        .collect();
    let outline = ThreadOutline {
        thread_kind: thread_kind.to_owned(),
        turn_count,
        user_message_count,
        assistant_message_count,
        tool_outcomes,
        recent_stop_reasons,
        crash_classes,
    };
    (outline, kept_rev)
}

/// Builds a double-scrubbed [ProblemReportBundle] from host-collected inputs.
pub fn build_problem_report(input: ProblemReportInput) -> ProblemReportBundle {
    let scrubber = Scrubber::new(&input.private_literals);
    let mut counts = RedactionSummary::default();

    let report_id = format!(
        "GOAT-{}",
        &Uuid::new_v4().simple().to_string()[..8].to_uppercase()
    );
    let created_at = Utc::now().to_rfc3339();

    let summary_pass1 = scrubber.scrub_text(input.request.summary.trim(), &mut counts);
    let summary = scrubber.scrub_text(&summary_pass1, &mut counts);

    let diagnostics = if input.request.include_diagnostics {
        input.diagnostics.map(|diag| {
            let pass1 = scrubber.scrub_json(diag, &mut counts);
            scrubber.scrub_json(pass1, &mut counts)
        })
    } else {
        None
    };

    let thread_outline = if input.request.include_thread_outline {
        input.thread_outline.map(|outline| ThreadOutline {
            thread_kind: scrubber.scrub_text(&outline.thread_kind, &mut counts),
            turn_count: outline.turn_count,
            user_message_count: outline.user_message_count,
            assistant_message_count: outline.assistant_message_count,
            tool_outcomes: outline
                .tool_outcomes
                .into_iter()
                .map(|t| ToolOutcomeSummary {
                    tool: scrubber.scrub_text(&t.tool, &mut counts),
                    succeeded: t.succeeded,
                    failed: t.failed,
                })
                .collect(),
            recent_stop_reasons: outline
                .recent_stop_reasons
                .into_iter()
                .map(|r| scrubber.scrub_text(&r, &mut counts))
                .collect(),
            crash_classes: outline.crash_classes,
        })
    } else {
        None
    };

    let transcript = if input.request.include_redacted_transcript {
        Some(build_redacted_transcript(
            &scrubber,
            &input.transcript_turns,
            &mut counts,
        ))
    } else {
        None
    };

    counts.recompute_total();

    let mut bundle = ProblemReportBundle {
        schema_version: PROBLEM_REPORT_SCHEMA_VERSION,
        report_id,
        created_at,
        category: input.request.category,
        summary,
        redaction_summary: counts,
        diagnostics,
        thread_outline,
        transcript,
        markdown_summary: String::new(),
    };
    let raw_markdown = render_markdown(&bundle);
    bundle.markdown_summary = scrubber.scrub_text(&raw_markdown, &mut bundle.redaction_summary);
    bundle.redaction_summary.recompute_total();
    bundle
}

fn build_redacted_transcript(
    scrubber: &Scrubber,
    raw_turns: &[RawTranscriptTurn],
    counts: &mut RedactionSummary,
) -> RedactedTranscript {
    // Pass 1: scrub newest turns first, enforcing per-turn char cap and 24 KiB total byte cap.
    let mut kept_rev: Vec<RedactedTranscriptTurn> = Vec::new();
    let mut used_bytes = 0usize;
    let mut omitted_older_turns = 0usize;
    let mut any_truncated = false;

    for raw in raw_turns.iter().rev() {
        let scrubbed_pass1 = scrubber.scrub_text(&raw.text, counts);
        let (char_capped, turn_clipped) =
            truncate_chars(&scrubbed_pass1, MAX_TRANSCRIPT_TURN_CHARS);
        let remaining = MAX_TRANSCRIPT_BYTES.saturating_sub(used_bytes);
        if remaining < 64 && !kept_rev.is_empty() {
            omitted_older_turns += 1;
            any_truncated = true;
            continue;
        }
        let (byte_capped, byte_clipped) = truncate_bytes_char_boundary(&char_capped, remaining);
        // Pass 2: scrub again after truncation so no partial token/literal survives a cut.
        let final_text = scrubber.scrub_text(&byte_capped, counts);
        let clipped = turn_clipped || byte_clipped;
        if clipped {
            any_truncated = true;
        }
        used_bytes += final_text.len();
        kept_rev.push(RedactedTranscriptTurn {
            role: raw.role.clone(),
            seq: raw.seq,
            text: final_text,
            truncated: clipped,
        });
    }
    kept_rev.reverse();
    let total_bytes = kept_rev.iter().map(|t| t.text.len()).sum();
    RedactedTranscript {
        turns: kept_rev,
        omitted_older_turns,
        truncated: any_truncated,
        total_bytes,
    }
}

fn render_markdown(bundle: &ProblemReportBundle) -> String {
    let report_id = &bundle.report_id;
    let created_at = &bundle.created_at;
    let category = bundle.category;
    let summary = &bundle.summary;
    let redactions = &bundle.redaction_summary;
    let diagnostics = bundle.diagnostics.as_ref();
    let outline = bundle.thread_outline.as_ref();
    let transcript = bundle.transcript.as_ref();
    let mut md = String::new();
    md.push_str(&format!("# GOAT Problem Report ({report_id})\n\n"));
    md.push_str(&format!("- **Created:** {created_at}\n"));
    md.push_str(&format!("- **Category:** {}\n", category.label()));
    if let Some(outline) = outline
        && !outline.crash_classes.is_empty()
    {
        let names: Vec<&str> = outline
            .crash_classes
            .iter()
            .map(|class| class.as_str())
            .collect();
        md.push_str(&format!("- **Crash class:** {}\n", names.join(", ")));
    } else if let Some(latest) = diagnostics
        .and_then(|diag| diag.pointer("/crashes/latest"))
        .and_then(|value| value.as_str())
    {
        md.push_str(&format!("- **Crash class:** {latest}\n"));
    }
    md.push_str(&format!(
        "- **Automatic redactions:** {} item(s) scrubbed (secrets: {}, paths: {}, emails: {}, URL params: {}, private context: {})\n\n",
        redactions.total_redactions,
        redactions.secrets,
        redactions.paths,
        redactions.emails,
        redactions.urls,
        redactions.private_context
    ));
    md.push_str("## Summary\n\n");
    if summary.is_empty() {
        md.push_str("_(no summary provided)_\n\n");
    } else {
        md.push_str(summary);
        md.push_str("\n\n");
    }
    if let Some(diag) = diagnostics {
        md.push_str("## System Diagnostics (Redacted)\n\n");
        if let Some(ver) = diag.get("serverVersion").and_then(Value::as_str) {
            md.push_str(&format!("- **Host version:** `{ver}`\n"));
        }
        if let Some(plat) = diag.get("platform").and_then(Value::as_str) {
            let arch = diag.get("arch").and_then(Value::as_str).unwrap_or("");
            md.push_str(&format!("- **Platform:** `{plat}` `{arch}`\n"));
        }
        if let Some(uptime) = diag.get("uptimeSec").and_then(Value::as_u64) {
            md.push_str(&format!("- **Uptime:** {uptime}s\n"));
        }
        if let Some(logs) = diag.get("recentLogs").and_then(Value::as_array) {
            let warn_err: Vec<&Value> = logs
                .iter()
                .filter(|entry| {
                    matches!(
                        entry.get("level").and_then(Value::as_str),
                        Some("warn" | "error" | "WARN" | "ERROR")
                    )
                })
                .take(20)
                .collect();
            if !warn_err.is_empty() {
                md.push_str("\n### Recent Host Warnings & Errors\n\n");
                for entry in warn_err {
                    let level = entry.get("level").and_then(Value::as_str).unwrap_or("warn");
                    let msg = entry.get("message").and_then(Value::as_str).unwrap_or("");
                    md.push_str(&format!("- `{level}`: {msg}\n"));
                }
            }
        }
        md.push('\n');
    }
    if let Some(outline) = outline {
        md.push_str("## Thread Outline\n\n");
        md.push_str(&format!(
            "- **Kind:** `{}` | **Turns:** {} (user: {}, assistant: {})\n",
            outline.thread_kind,
            outline.turn_count,
            outline.user_message_count,
            outline.assistant_message_count
        ));
        if !outline.tool_outcomes.is_empty() {
            md.push_str("- **Tools:** ");
            let parts: Vec<String> = outline
                .tool_outcomes
                .iter()
                .map(|t| format!("`{}` (ok: {}, failed: {})", t.tool, t.succeeded, t.failed))
                .collect();
            md.push_str(&parts.join(", "));
            md.push('\n');
        }
        md.push('\n');
    }
    if let Some(transcript) = transcript {
        md.push_str("## Redacted Transcript\n\n");
        if transcript.omitted_older_turns > 0 {
            md.push_str(&format!(
                "_({} older turn(s) omitted to stay within the 24 KiB cap)_\n\n",
                transcript.omitted_older_turns
            ));
        }
        for turn in &transcript.turns {
            md.push_str(&format!(
                "### {} (seq {})\n\n{}\n\n",
                turn.role, turn.seq, turn.text
            ));
        }
    }
    md
}
