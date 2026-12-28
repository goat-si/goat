//! Privacy-first, host-assembled Problem Report bundle and multi-pass redactor.
//!
//! Builds a copyable/downloadable diagnostics + optional thread outline + optional redacted
//! transcript bundle strictly on the host (never trusting client-supplied transcripts or
//! diagnostics blobs). Performs two-pass scrubbing across both JSON string values and object
//! keys using exact host private literals, `goat2-secret-redaction` diagnostic rules, and
//! linear-time (ReDoS-free) scanners for OS home paths, emails, and `http(s)` URL query/fragment
//! parameters. Device, network, chat and person ids become numbered markers ("[DEVICE_1]").

use std::collections::BTreeMap;

use chrono::Utc;
use goat2_contracts::{LogEvent, LogLine, TurnItemBody, TurnItemStatus};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::problem_report_scrub::Scrubber;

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
    pub(crate) fn recompute_total(&mut self) {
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
    scrubber.learn(&input);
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
