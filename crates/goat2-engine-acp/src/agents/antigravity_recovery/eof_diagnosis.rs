//! Antigravity repeated stream-EOF step diagnosis and 2-EOF session rotation policy.
//!
//! Distinguishes genuine `STREAM_READING_EOF` failures (transport EOF with no HTTP API error
//! body) from HTTP API errors that merely quote EOF text in their error payload, requires a
//! completed `PLANNER_RESPONSE` step to count `reached_model`, and rotates to a fresh session
//! only after two consecutive pre-model stream EOFs with no intervening checkpoint.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::{
    AntigravityMidTurnFailure, AntigravityRecoveryPlan, MAX_RETIRED_SESSIONS, MAX_SCAN_BYTES,
    RetiredSessions, bounded_slice, error_text, truncate_chars,
};
use crate::agents::antigravity_transcript::TranscriptStepDiagnosis;
use crate::flavor::PromptError;
use crate::stderr::sanitize_error_text;

/// Number of consecutive pre-model genuine `STREAM_READING_EOF` failures (with no intervening
/// checkpoint) required before retiring the session and rotating to a fresh one.
pub const STREAM_EOF_ROTATION_THRESHOLD: u32 = 2;

/// Classification of whether a prompt error represents a genuine stream-reading EOF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamEofKind {
    /// Genuine stream-reading EOF with no HTTP API error body.
    StreamReadingEof,
    /// HTTP 4xx/5xx API error body that happens to quote EOF text.
    HttpErrorQuotingEof,
    /// Unrelated error (no stream EOF signature).
    NotStreamEof,
}

/// Recovery decision produced for an Antigravity session after inspecting step state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamEofAction {
    /// Not a genuine stream-reading EOF (e.g. HTTP error quoting EOF); no EOF streak change.
    NotApplicable { kind: StreamEofKind },
    /// Genuine stream EOF occurred after a completed `PLANNER_RESPONSE` step (`reached_model`);
    /// streak resets and the session is kept while the process restarts.
    RestartKeepSessionPostModel,
    /// Pre-model genuine stream EOF below the rotation threshold (1st consecutive, or reset by
    /// an intervening checkpoint). Restart the process and retry the same session.
    RestartKeepSession { consecutive_pre_model_eofs: u32 },
    /// Reached [STREAM_EOF_ROTATION_THRESHOLD] consecutive pre-model stream EOFs with no
    /// intervening checkpoint: retire the poisoned session so the next turn opens a fresh one.
    RotateFreshSession { consecutive_pre_model_eofs: u32 },
}

#[derive(Debug, Clone, Default)]
struct SessionEofStreak {
    consecutive_pre_model_eofs: u32,
    last_checkpoint_marker: Option<u64>,
}

#[derive(Default)]
struct StreamEofState {
    order: VecDeque<String>,
    sessions: HashMap<String, SessionEofStreak>,
}

impl StreamEofState {
    fn entry_mut(&mut self, id: &str) -> &mut SessionEofStreak {
        if !self.sessions.contains_key(id) {
            while self.order.len() >= MAX_RETIRED_SESSIONS {
                if let Some(oldest) = self.order.pop_front() {
                    self.sessions.remove(&oldest);
                }
            }
            self.order.push_back(id.to_owned());
        }
        self.sessions.entry(id.to_owned()).or_default()
    }

    fn remove(&mut self, id: &str) {
        if self.sessions.remove(id).is_some() {
            self.order.retain(|existing| existing != id);
        }
    }
}

/// Bounded, clone-shared tracker for consecutive pre-model `STREAM_READING_EOF` occurrences.
#[derive(Clone, Default)]
pub struct StreamEofTracker {
    inner: Arc<Mutex<StreamEofState>>,
}

impl std::fmt::Debug for StreamEofTracker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let len = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .sessions
            .len();
        f.debug_struct("StreamEofTracker")
            .field("tracked_sessions", &len)
            .finish()
    }
}

impl StreamEofTracker {
    /// Current consecutive pre-model stream EOF count for `session_id`.
    pub fn consecutive_count(&self, session_id: &str) -> u32 {
        let id = session_id.trim();
        if id.is_empty() {
            return 0;
        }
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .sessions
            .get(id)
            .map_or(0, |entry| entry.consecutive_pre_model_eofs)
    }

    /// Clear any recorded EOF streak for `session_id` (e.g. after model progress or new session).
    pub fn reset(&self, session_id: &str) {
        let id = session_id.trim();
        if id.is_empty() {
            return;
        }
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
    }

    /// Record an intervening checkpoint for `session_id`, resetting any open pre-model EOF streak.
    pub fn note_checkpoint(&self, session_id: &str, checkpoint_marker: Option<u64>) {
        let id = session_id.trim();
        if id.is_empty() {
            return;
        }
        let mut state = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let entry = state.entry_mut(id);
        entry.consecutive_pre_model_eofs = 0;
        if let Some(marker) = checkpoint_marker {
            entry.last_checkpoint_marker = Some(
                entry
                    .last_checkpoint_marker
                    .map_or(marker, |prev| prev.max(marker)),
            );
        }
    }

    /// Evaluate `error` and local `diagnosis` for `session_id`, update the consecutive pre-model
    /// EOF streak, and retire `session_id` in `retired` when the 2-EOF threshold is reached.
    pub fn diagnose_and_record(
        &self,
        session_id: &str,
        error: &PromptError,
        diagnosis: &TranscriptStepDiagnosis,
        retired: &RetiredSessions,
    ) -> StreamEofAction {
        let kind = classify_stream_eof_error(error, Some(diagnosis));
        let id = session_id.trim();
        if kind != StreamEofKind::StreamReadingEof {
            // Any intervening HTTP API response (even without EOF text), completed model step,
            // or checkpoint breaks a consecutive pre-model stream-EOF streak.
            if !id.is_empty()
                && (kind == StreamEofKind::HttpErrorQuotingEof
                    || diagnosis.reached_model
                    || diagnosis.has_checkpoint
                    || diagnosis.has_http_api_error_body
                    || has_http_api_error_body(error))
            {
                self.reset(id);
            }
            return StreamEofAction::NotApplicable { kind };
        }
        if diagnosis.reached_model {
            if !id.is_empty() {
                self.reset(id);
            }
            return StreamEofAction::RestartKeepSessionPostModel;
        }
        if id.is_empty() {
            return StreamEofAction::RestartKeepSession {
                consecutive_pre_model_eofs: 1,
            };
        }

        let count = {
            let mut state = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let entry = state.entry_mut(id);
            let checkpoint_intervened = diagnosis.has_checkpoint
                || match (
                    diagnosis.latest_checkpoint_marker,
                    entry.last_checkpoint_marker,
                ) {
                    (Some(latest), Some(prev)) => latest > prev,
                    (Some(_), None) if entry.consecutive_pre_model_eofs > 0 => true,
                    _ => false,
                };
            if checkpoint_intervened {
                entry.consecutive_pre_model_eofs = 0;
            }
            if let Some(marker) = diagnosis.latest_checkpoint_marker {
                entry.last_checkpoint_marker = Some(
                    entry
                        .last_checkpoint_marker
                        .map_or(marker, |prev| prev.max(marker)),
                );
            }
            entry.consecutive_pre_model_eofs = entry.consecutive_pre_model_eofs.saturating_add(1);
            let count = entry.consecutive_pre_model_eofs;
            if count >= STREAM_EOF_ROTATION_THRESHOLD {
                state.remove(id);
            }
            count
        };

        if count >= STREAM_EOF_ROTATION_THRESHOLD {
            retired.retire(id);
            StreamEofAction::RotateFreshSession {
                consecutive_pre_model_eofs: count,
            }
        } else {
            StreamEofAction::RestartKeepSession {
                consecutive_pre_model_eofs: count,
            }
        }
    }
}

/// Classify whether `error` (and optional local transcript `diagnosis`) is a genuine
/// `STREAM_READING_EOF` with no HTTP API error body, or an HTTP error quoting EOF.
pub fn classify_stream_eof_error(
    error: &PromptError,
    diagnosis: Option<&TranscriptStepDiagnosis>,
) -> StreamEofKind {
    let text = error_text(error, &[]);
    let mentions_eof = mentions_stream_reading_eof_text(&text)
        || diagnosis.is_some_and(|d| d.has_stream_reading_eof_step);
    if !mentions_eof {
        return StreamEofKind::NotStreamEof;
    }
    if has_http_api_error_body(error) || diagnosis.is_some_and(|d| d.has_http_api_error_body) {
        return StreamEofKind::HttpErrorQuotingEof;
    }
    StreamEofKind::StreamReadingEof
}

/// Build an [AntigravityRecoveryPlan] for a [StreamEofAction] returned by [StreamEofTracker].
pub fn plan_for_stream_eof_action(
    error: &PromptError,
    action: StreamEofAction,
    extra_secrets: &[String],
) -> Option<AntigravityRecoveryPlan> {
    let safe_msg =
        sanitize_error_text(bounded_slice(&error.message, MAX_SCAN_BYTES), extra_secrets);
    let detail = if safe_msg.is_empty() {
        "STREAM_READING_EOF".to_owned()
    } else {
        truncate_chars(&safe_msg, 240)
    };
    match action {
        StreamEofAction::NotApplicable { .. } => None,
        StreamEofAction::RestartKeepSessionPostModel => Some(AntigravityRecoveryPlan {
            failure: AntigravityMidTurnFailure::TransientTransportDrop {
                reason: detail.clone(),
            },
            restart_process: true,
            retire_session: false,
            user_message: Some(format!(
                "Antigravity's stream ended after model output ({detail}). The local agent process will restart on your next retry."
            )),
            usage_limit_reset_at: None,
        }),
        StreamEofAction::RestartKeepSession { .. } => Some(AntigravityRecoveryPlan {
            failure: AntigravityMidTurnFailure::TransientTransportDrop {
                reason: detail.clone(),
            },
            restart_process: true,
            retire_session: false,
            user_message: Some(format!(
                "Antigravity's connection dropped mid-turn ({detail}). The local agent process will restart on your next retry."
            )),
            usage_limit_reset_at: None,
        }),
        StreamEofAction::RotateFreshSession {
            consecutive_pre_model_eofs,
        } => Some(AntigravityRecoveryPlan {
            failure: AntigravityMidTurnFailure::RepeatedPreModelStreamEof {
                consecutive_eofs: consecutive_pre_model_eofs,
                reason: detail.clone(),
            },
            restart_process: true,
            retire_session: true,
            user_message: Some(format!(
                "Antigravity hit {consecutive_pre_model_eofs} consecutive pre-model stream EOFs ({detail}). The session was retired; send your message again to continue in a fresh session."
            )),
            usage_limit_reset_at: None,
        }),
    }
}

/// True when `error` carries an HTTP 4xx/5xx API error body (either in structured `error.data`
/// fields or in its message/data text), so quoted EOF strings inside an API response are never
/// misclassified as a raw stream-reading EOF.
pub fn has_http_api_error_body(error: &PromptError) -> bool {
    if let Some(data) = error.data.as_ref()
        && json_has_http_api_error_body(data, 0)
    {
        return true;
    }
    has_http_api_error_body_text(&error_text(error, &[]))
}

/// True when `text` contains a raw stream-reading EOF marker.
pub(crate) fn mentions_stream_reading_eof_text(text: &str) -> bool {
    let lower = bounded_slice(text, MAX_SCAN_BYTES).to_ascii_lowercase();
    const EXPLICIT_MARKERS: &[&str] = &[
        "stream_reading_eof",
        "unexpected eof",
        "early eof",
        "eof while reading",
        "stream ended unexpectedly",
        "error reading a body from connection",
    ];
    if EXPLICIT_MARKERS.iter().any(|m| lower.contains(m)) {
        return true;
    }
    has_word(&lower, "eof")
        && [
            "stream",
            "reading",
            "body",
            "grpc",
            "h2",
            "http2",
            "transport",
        ]
        .iter()
        .any(|ctx| lower.contains(ctx))
}

/// True when `text` describes an HTTP 4xx/5xx API error response (as opposed to a transport
/// stream drop with no HTTP error body).
pub(crate) fn has_http_api_error_body_text(text: &str) -> bool {
    let lower = bounded_slice(text, MAX_SCAN_BYTES).to_ascii_lowercase();
    if has_http_status_code_marker(&lower) {
        return true;
    }
    // Structured REST/JSON API error body envelopes embedded inline in text.
    let has_json_error_envelope = lower.contains("\"error\"")
        && (lower.contains("\"code\"")
            || lower.contains("\"status\"")
            || lower.contains("\"message\""));
    if has_json_error_envelope && has_api_error_status_word(&lower) {
        return true;
    }
    lower.contains("agent executor error:") && lower.contains("status:")
}

fn json_has_http_api_error_body(value: &Value, depth: usize) -> bool {
    if depth > 6 {
        return false;
    }
    match value {
        Value::Object(map) => {
            for key in [
                "httpStatus",
                "http_status",
                "statusCode",
                "status_code",
                "status",
                "code",
            ] {
                if let Some(val) = map.get(key)
                    && is_http_error_status_value(val)
                {
                    return true;
                }
            }
            if let Some(body) = map
                .get("responseBody")
                .or_else(|| map.get("response_body"))
                .or_else(|| map.get("httpBody"))
                .or_else(|| map.get("body"))
                .and_then(Value::as_str)
                && !body.trim().is_empty()
                && (has_http_api_error_body_text(body) || body.trim_start().starts_with('{'))
            {
                return true;
            }
            map.values()
                .any(|v| json_has_http_api_error_body(v, depth + 1))
        }
        Value::Array(items) => items
            .iter()
            .take(16)
            .any(|v| json_has_http_api_error_body(v, depth + 1)),
        _ => false,
    }
}

fn is_http_error_status_value(value: &Value) -> bool {
    match value {
        Value::Number(n) => n.as_u64().is_some_and(|code| (400..=599).contains(&code)),
        Value::String(s) => s
            .trim()
            .parse::<u16>()
            .is_ok_and(|code| (400..=599).contains(&code)),
        _ => false,
    }
}

fn has_http_status_code_marker(lower: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "http ",
        "http/1.0 ",
        "http/1.1 ",
        "http/2 ",
        "http/2.0 ",
        "http/3 ",
        "http_status ",
        "http_status:",
        "http_status=",
        "httpstatus ",
        "httpstatus:",
        "httpstatus=",
        "status ",
        "status:",
        "status=",
        "statuscode ",
        "statuscode:",
        "statuscode=",
        "status_code ",
        "status_code:",
        "status_code=",
        "error ",
        "code ",
        "code:",
        "code=",
        "\"code\":",
        "\"statuscode\":",
        "\"status_code\":",
    ];
    for prefix in PREFIXES {
        let mut rest = lower;
        while let Some(pos) = rest.find(prefix) {
            let after = rest[pos + prefix.len()..].trim_start_matches([' ', '"', '\'']);
            let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
            let boundary_ok = after[digits.len()..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_ascii_alphanumeric());
            if digits.len() == 3
                && boundary_ok
                && digits
                    .parse::<u16>()
                    .is_ok_and(|code| (400..=599).contains(&code))
            {
                return true;
            }
            rest = &rest[pos + prefix.len()..];
        }
    }
    false
}

fn has_api_error_status_word(lower: &str) -> bool {
    const STATUSES: &[&str] = &[
        "bad_request",
        "bad request",
        "invalid_argument",
        "failed_precondition",
        "permission_denied",
        "unauthenticated",
        "not_found",
        "internal",
        "internal server error",
        "bad gateway",
        "service unavailable",
        "gateway timeout",
        "unprocessable",
    ];
    STATUSES.iter().any(|s| lower.contains(s))
}

fn has_word(lower: &str, needle: &str) -> bool {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| word == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::antigravity_recovery::classify_prompt_error;
    use crate::agents::antigravity_transcript::{TranscriptBaseline, parse_eof_step_diagnosis};
    use serde_json::json;

    fn prompt_err(message: &str, data: Option<Value>) -> PromptError {
        PromptError {
            code: -32603,
            message: message.to_owned(),
            data,
        }
    }

    #[test]
    fn http_errors_quoting_eof_are_not_classified_as_stream_reading_eof() {
        let cases = [
            prompt_err(
                "HTTP 500 Internal Server Error: {\"error\":{\"code\":500,\"message\":\"unexpected EOF in body\"}}",
                None,
            ),
            prompt_err(
                "Error 400, Message: parser hit early EOF, Status: INVALID_ARGUMENT",
                None,
            ),
            prompt_err(
                "unexpected EOF while reading upstream response",
                Some(json!({"httpStatus": 502, "body": "{\"error\":\"bad gateway\"}"})),
            ),
        ];
        let retired = RetiredSessions::default();
        let empty = TranscriptStepDiagnosis::default();
        for err in &cases {
            assert_eq!(
                classify_stream_eof_error(err, Some(&empty)),
                StreamEofKind::HttpErrorQuotingEof
            );
            assert!(classify_prompt_error(err).is_none(), "{err:?}");
            assert_eq!(
                retired.diagnose_and_record_stream_eof("sess-http", err, &empty),
                StreamEofAction::NotApplicable {
                    kind: StreamEofKind::HttpErrorQuotingEof
                }
            );
        }
        assert_eq!(retired.consecutive_pre_model_eofs("sess-http"), 0);
        assert!(!retired.is_retired("sess-http"));
        assert_eq!(
            crate::agents::antigravity_recovery::classify_stderr_line(
                "ERROR: HTTP 500 Internal Server Error: STREAM_READING_EOF"
            ),
            crate::flavor::StderrLine::Ignore
        );

        // Transcript-only HTTP API error vetoes bare STREAM_READING_EOF even in the combined
        // classifier, and an intervening non-EOF HTTP 500 resets the consecutive EOF streak.
        let bare_eof = prompt_err("STREAM_READING_EOF", None);
        let http_step = TranscriptStepDiagnosis {
            has_http_api_error_body: true,
            ..Default::default()
        };
        assert_eq!(
            crate::agents::antigravity_recovery::classify_prompt_error_with_eof_diagnosis(
                "sess-veto",
                &bare_eof,
                &http_step,
                &retired,
                None,
                &[],
            ),
            None
        );
        assert_eq!(
            retired.diagnose_and_record_stream_eof("sess-gap", &bare_eof, &empty),
            StreamEofAction::RestartKeepSession {
                consecutive_pre_model_eofs: 1
            }
        );
        let plain_http_500 = prompt_err("HTTP 500 Internal Server Error", None);
        assert_eq!(
            retired.diagnose_and_record_stream_eof("sess-gap", &plain_http_500, &empty),
            StreamEofAction::NotApplicable {
                kind: StreamEofKind::NotStreamEof
            }
        );
        assert_eq!(retired.consecutive_pre_model_eofs("sess-gap"), 0);
        assert_eq!(
            retired.diagnose_and_record_stream_eof("sess-gap", &bare_eof, &empty),
            StreamEofAction::RestartKeepSession {
                consecutive_pre_model_eofs: 1
            }
        );
        assert!(!retired.is_retired("sess-gap"));
    }

    #[test]
    fn rotates_only_after_two_consecutive_pre_model_stream_eofs_without_checkpoint() {
        let eof = prompt_err(
            "STREAM_READING_EOF: unexpected EOF while reading stream",
            None,
        );
        let retired = RetiredSessions::default();
        let pre_model = parse_eof_step_diagnosis(
            format!(
                "{}\n{}",
                json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "hi"}),
                json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "RUNNING", "content": ""}),
            )
            .as_bytes(),
            TranscriptBaseline::default(),
        );
        assert!(!pre_model.reached_model);

        assert_eq!(
            retired.diagnose_and_record_stream_eof("sess-1", &eof, &pre_model),
            StreamEofAction::RestartKeepSession {
                consecutive_pre_model_eofs: 1
            }
        );
        assert!(!retired.is_retired("sess-1"));

        let with_checkpoint = parse_eof_step_diagnosis(
            format!(
                "{}\n{}",
                json!({"step_index": 2, "type": "CHECKPOINT", "status": "DONE"}),
                json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "ERROR", "error": "STREAM_READING_EOF"}),
            )
            .as_bytes(),
            TranscriptBaseline::default(),
        );
        assert_eq!(
            retired.diagnose_and_record_stream_eof("sess-1", &eof, &with_checkpoint),
            StreamEofAction::RestartKeepSession {
                consecutive_pre_model_eofs: 1
            }
        );
        assert!(!retired.is_retired("sess-1"));

        let second = retired.diagnose_and_record_stream_eof("sess-1", &eof, &pre_model);
        assert_eq!(
            second,
            StreamEofAction::RotateFreshSession {
                consecutive_pre_model_eofs: 2
            }
        );
        assert!(retired.is_retired("sess-1"));
        let plan = plan_for_stream_eof_action(&eof, second, &[]).expect("rotation plan");
        assert!(plan.restart_process && plan.retire_session);

        let post_model = parse_eof_step_diagnosis(
            format!(
                "{}\n{}",
                json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "hi"}),
                json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "answer"}),
            )
            .as_bytes(),
            TranscriptBaseline::default(),
        );
        assert!(post_model.reached_model);
        assert_eq!(
            retired.diagnose_and_record_stream_eof("sess-post", &eof, &pre_model),
            StreamEofAction::RestartKeepSession {
                consecutive_pre_model_eofs: 1
            }
        );
        assert_eq!(
            retired.diagnose_and_record_stream_eof("sess-post", &eof, &post_model),
            StreamEofAction::RestartKeepSessionPostModel
        );
        assert_eq!(retired.consecutive_pre_model_eofs("sess-post"), 0);
        assert!(!retired.is_retired("sess-post"));
    }
}
