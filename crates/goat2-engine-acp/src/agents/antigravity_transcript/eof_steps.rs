//! Local transcript step diagnosis for unexpected Antigravity stream EOFs.
//!
//! Reads the session's `transcript.jsonl` relative to a turn baseline to determine:
//! - whether the model actually completed a `PLANNER_RESPONSE` step (`reached_model`),
//! - whether an intervening checkpoint step occurred, and
//! - whether step-level errors record an HTTP API error body versus a raw stream-reading EOF.

use std::path::Path;

use serde_json::Value;

use super::{TranscriptBaseline, names_an_error, read_bounded_transcript, transcript_path};
use crate::agents::antigravity_recovery::eof_diagnosis::{
    has_http_api_error_body_text, mentions_stream_reading_eof_text,
};

/// Step-level diagnosis extracted from an Antigravity session's local `transcript.jsonl`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranscriptStepDiagnosis {
    /// True only when at least one `PLANNER_RESPONSE` step after the baseline completed
    /// (`status == "DONE"` with no error). Pending, running, cancelled, or errored planner steps
    /// do not count as having reached the model.
    pub reached_model: bool,
    /// Count of completed, error-free `PLANNER_RESPONSE` steps after the baseline.
    pub completed_planner_steps: usize,
    /// True when at least one checkpoint step occurred after the baseline.
    pub has_checkpoint: bool,
    /// Highest step index or ordinal of any checkpoint step seen in the transcript.
    pub latest_checkpoint_marker: Option<u64>,
    /// True when an error step after the baseline carries an HTTP API error body.
    pub has_http_api_error_body: bool,
    /// True when an error step after the baseline records a stream-reading EOF without an HTTP
    /// API error body.
    pub has_stream_reading_eof_step: bool,
    /// Total valid JSON object steps observed in the inspected transcript slice.
    pub total_steps: usize,
}

/// Inspect `session_id`'s local `transcript.jsonl` inside `profile` (enforcing UUID and profile
/// containment checks) relative to `baseline`.
pub fn inspect_session_eof_steps(
    profile: &Path,
    session_id: &str,
    baseline: TranscriptBaseline,
) -> Option<TranscriptStepDiagnosis> {
    let path = transcript_path(profile, session_id)?;
    let (bytes, file_len, truncated) = read_bounded_transcript(&path).ok()?;
    Some(parse_eof_step_diagnosis_with_meta(
        &bytes, file_len, truncated, baseline,
    ))
}

/// Parse transcript JSONL bytes relative to `baseline` into a [TranscriptStepDiagnosis].
pub fn parse_eof_step_diagnosis(
    bytes: &[u8],
    baseline: TranscriptBaseline,
) -> TranscriptStepDiagnosis {
    parse_eof_step_diagnosis_with_meta(bytes, bytes.len() as u64, false, baseline)
}

fn parse_eof_step_diagnosis_with_meta(
    bytes: &[u8],
    file_len: u64,
    truncated: bool,
    baseline: TranscriptBaseline,
) -> TranscriptStepDiagnosis {
    let text = String::from_utf8_lossy(bytes);
    let mut diagnosis = TranscriptStepDiagnosis::default();
    let mut saw_user_input_in_tail = false;
    let file_grew = file_len > baseline.file_len;

    for line in text.lines() {
        let Ok(Value::Object(step)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let current_ordinal = diagnosis.total_steps;
        diagnosis.total_steps += 1;

        let step_idx = step.get("step_index").and_then(Value::as_u64);
        let step_type = step.get("type").and_then(Value::as_str);
        if step_type == Some("USER_INPUT") {
            saw_user_input_in_tail = true;
        }

        let is_checkpoint = is_checkpoint_step(step_type, &step);
        if is_checkpoint {
            let marker = step_idx.unwrap_or(current_ordinal as u64);
            diagnosis.latest_checkpoint_marker = Some(
                diagnosis
                    .latest_checkpoint_marker
                    .map_or(marker, |prev| prev.max(marker)),
            );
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

        if !is_after_baseline {
            continue;
        }

        if is_checkpoint {
            diagnosis.has_checkpoint = true;
        }

        let status = step.get("status").and_then(Value::as_str);
        let has_error_field = step.get("error").is_some_and(names_an_error);
        let is_error_status = status.is_some_and(|s| s.eq_ignore_ascii_case("ERROR"));

        if step_type == Some("PLANNER_RESPONSE") && status == Some("DONE") && !has_error_field {
            diagnosis.reached_model = true;
            diagnosis.completed_planner_steps += 1;
        }

        if has_error_field || is_error_status {
            let error_summary = collect_step_error_text(&step, is_error_status);
            if !error_summary.is_empty() {
                if has_http_api_error_body_text(&error_summary) {
                    diagnosis.has_http_api_error_body = true;
                } else if mentions_stream_reading_eof_text(&error_summary) {
                    diagnosis.has_stream_reading_eof_step = true;
                }
            }
        }
    }

    diagnosis
}

fn is_checkpoint_step(step_type: Option<&str>, step: &serde_json::Map<String, Value>) -> bool {
    if step.get("checkpoint").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    step_type.is_some_and(|kind| {
        kind.eq_ignore_ascii_case("CHECKPOINT")
            || kind.eq_ignore_ascii_case("SESSION_CHECKPOINT")
            || kind.eq_ignore_ascii_case("CONTEXT_CHECKPOINT")
    })
}

fn collect_step_error_text(step: &serde_json::Map<String, Value>, include_content: bool) -> String {
    let mut parts = Vec::new();
    if let Some(error) = step.get("error") {
        collect_value_text(error, 0, &mut parts);
    }
    if include_content
        && let Some(content) = step.get("content").and_then(Value::as_str)
        && !content.trim().is_empty()
    {
        parts.push(content.trim().to_owned());
    }
    parts.join(" ")
}

fn collect_value_text(value: &Value, depth: usize, out: &mut Vec<String>) {
    if depth > 4 || out.len() >= 16 {
        return;
    }
    match value {
        Value::String(s) if !s.trim().is_empty() => out.push(s.trim().to_owned()),
        Value::Number(n) => out.push(n.to_string()),
        Value::Object(map) => {
            for (k, v) in map {
                if matches!(
                    k.as_str(),
                    "status"
                        | "statusCode"
                        | "status_code"
                        | "httpStatus"
                        | "http_status"
                        | "code"
                        | "message"
                        | "body"
                        | "responseBody"
                        | "response_body"
                        | "error"
                        | "reason"
                        | "details"
                ) {
                    if let Value::Number(n) = v {
                        out.push(format!("{k}: {n}"));
                    } else {
                        collect_value_text(v, depth + 1, out);
                    }
                }
            }
        }
        Value::Array(items) => {
            for item in items.iter().take(8) {
                collect_value_text(item, depth + 1, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn jsonl(steps: &[Value]) -> Vec<u8> {
        steps
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            .into_bytes()
    }

    #[test]
    fn reached_model_requires_completed_error_free_planner_response() {
        let incomplete = jsonl(&[
            json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "hi"}),
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "RUNNING", "content": ""}),
            json!({"step_index": 2, "type": "PLANNER_RESPONSE", "status": "ERROR", "error": "STREAM_READING_EOF"}),
            json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "error": "failed"}),
        ]);
        let diag = parse_eof_step_diagnosis(&incomplete, TranscriptBaseline::default());
        assert!(!diag.reached_model);
        assert_eq!(diag.completed_planner_steps, 0);
        assert!(diag.has_stream_reading_eof_step);
        assert!(!diag.has_http_api_error_body);

        let completed = jsonl(&[
            json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "hi"}),
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "hello"}),
        ]);
        let diag_ok = parse_eof_step_diagnosis(&completed, TranscriptBaseline::default());
        assert!(diag_ok.reached_model);
        assert_eq!(diag_ok.completed_planner_steps, 1);
    }

    #[test]
    fn detects_checkpoints_and_http_api_error_bodies_in_steps() {
        let steps = jsonl(&[
            json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "go"}),
            json!({"step_index": 1, "type": "CHECKPOINT", "status": "DONE"}),
            json!({"step_index": 2, "type": "PLANNER_RESPONSE", "status": "ERROR",
                "error": {"statusCode": 500, "message": "HTTP 500: unexpected EOF in upstream JSON"}}),
        ]);
        let diag = parse_eof_step_diagnosis(&steps, TranscriptBaseline::default());
        assert!(!diag.reached_model);
        assert!(diag.has_checkpoint);
        assert_eq!(diag.latest_checkpoint_marker, Some(1));
        assert!(diag.has_http_api_error_body);
        assert!(!diag.has_stream_reading_eof_step);
    }
}
