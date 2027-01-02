//! Mid-stream failure classifier and recovery policy for the Antigravity ACP adapter.
//!
//! Classifies mid-turn JSON-RPC and stderr failures into actionable recovery categories:
//! - [`AntigravityMidTurnFailure::TransientTransportDrop`]: gRPC / HTTP2 / transport stream drop
//!   mid-turn; restarts the wedged `agy` process so the next turn starts cleanly.
//! - [`AntigravityMidTurnFailure::QuotaExhausted`]: HTTP 429 / `RESOURCE_EXHAUSTED`, or a plain
//!   "quota reached" message that carries neither, with optional `quotaResetTimeStamp` extracted
//!   from nested `error.data` or inline text; surfaces structured reset metadata without thrashing
//!   process restarts. Spent AI credits are this stop too, with their own message.
//! - [`AntigravityMidTurnFailure::CorruptedThinkingSignature`]: Gemini thinking/thought signature
//!   mismatch on resume or continuation; retires the poisoned session id so the next turn opens a
//!   fresh session (`session/new`) instead of looping on `session/resume`.
//! - [`AntigravityMidTurnFailure::ModelUnavailable`], [`AntigravityMidTurnFailure::ModelCapacityExhausted`]
//!   and [`AntigravityMidTurnFailure::TlsVerificationFailed`]: failures of the service that never count
//!   against the account ([service_failures]).
//! - [`AntigravityMidTurnFailure::AbandonedToolTurn`] and
//!   [`AntigravityMidTurnFailure::ContextOverflow`]: a history the model refuses for good ([history]).

pub(crate) mod answer;
pub mod eof_diagnosis;
pub(crate) mod history;
pub mod process_isolation;
pub(crate) mod service_failures;

pub use eof_diagnosis::{
    STREAM_EOF_ROTATION_THRESHOLD, StreamEofAction, StreamEofKind, StreamEofTracker,
    classify_stream_eof_error, has_http_api_error_body, plan_for_stream_eof_action,
};
pub use process_isolation::{
    EXPERIMENTAL_SHARED_PROCESS_ENV, ProcessIsolationMode, SharedProcessDenied,
    enforce_process_isolation, enforce_process_isolation_with, is_shared_process_opt_in_value,
    resolve_process_isolation_from_env, resolve_process_isolation_with,
};

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use goat2_engine_api::AccountErrorCode;
use serde_json::Value;

use crate::agents::antigravity_auth;
use crate::flavor::{PromptError, StderrLine};
use crate::stderr::sanitize_error_text;

const MAX_SCAN_BYTES: usize = 16 * 1024;
const MAX_JSON_DEPTH: usize = 8;
const MAX_JSON_NODES: usize = 64;
const MAX_TIMESTAMP_LEN: usize = 64;
const MAX_RETIRED_SESSIONS: usize = 256;

/// Bounded, clone-shared registry of poisoned Antigravity session ids whose history must not be
/// resumed on the next turn (cloned across `Antigravity::with_home` and `with_target`).
#[derive(Clone, Default)]
pub struct RetiredSessions {
    inner: Arc<Mutex<RetiredSessionSet>>,
    /// The replay ids of messages whose session was retired because it no longer fit.
    overflowed: Arc<Mutex<RetiredSessionSet>>,
    /// Consecutive pre-model `STREAM_READING_EOF` counts per session.
    eof_tracker: StreamEofTracker,
}

#[derive(Default)]
struct RetiredSessionSet {
    order: VecDeque<String>,
    ids: HashSet<String>,
}

impl RetiredSessionSet {
    fn insert(&mut self, id: &str) {
        if self.ids.contains(id) {
            return;
        }
        while self.order.len() >= MAX_RETIRED_SESSIONS {
            if let Some(oldest) = self.order.pop_front() {
                self.ids.remove(&oldest);
            }
        }
        self.order.push_back(id.to_owned());
        self.ids.insert(id.to_owned());
    }
}

impl std::fmt::Debug for RetiredSessions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let len = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .ids
            .len();
        f.debug_struct("RetiredSessions")
            .field("count", &len)
            .finish()
    }
}

impl RetiredSessions {
    /// Mark `session_id` as retired so the next handshake opens a fresh session instead of
    /// resuming the corrupted history.
    pub fn retire(&self, session_id: &str) {
        let id = session_id.trim();
        if id.is_empty() {
            return;
        }
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id);
    }

    /// True if `session_id` was retired because of an unrecoverable session-history error.
    pub fn is_retired(&self, session_id: &str) -> bool {
        let id = session_id.trim();
        if id.is_empty() {
            return false;
        }
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .ids
            .contains(id)
    }

    /// The message `replay_id` did not fit, and the session it was sent to is retired.
    pub(crate) fn message_overflowed(&self, replay_id: &str) {
        self.overflowed
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(replay_id);
    }

    pub(crate) fn has_overflowed(&self, replay_id: &str) -> bool {
        self.overflowed
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .ids
            .contains(replay_id)
    }

    /// The message fits after all.
    pub(crate) fn message_answered(&self, replay_id: &str) {
        let mut set = self.overflowed.lock().unwrap_or_else(|p| p.into_inner());
        if set.ids.remove(replay_id) {
            set.order.retain(|id| id != replay_id);
        }
    }

    /// Diagnose a prompt error against local transcript step state, updating consecutive
    /// pre-model `STREAM_READING_EOF` counts and retiring `session_id` after 2 consecutive
    /// pre-model EOFs with no intervening checkpoint.
    pub fn diagnose_and_record_stream_eof(
        &self,
        session_id: &str,
        error: &PromptError,
        diagnosis: &crate::agents::antigravity_transcript::TranscriptStepDiagnosis,
    ) -> StreamEofAction {
        self.eof_tracker
            .diagnose_and_record(session_id, error, diagnosis, self)
    }

    /// Inspect `session_id`'s local transcript under `profile` relative to `baseline` and apply
    /// the 2-EOF rotation policy. Falls back to an empty step diagnosis when no transcript exists
    /// yet (pre-model state).
    pub fn diagnose_and_record_stream_eof_from_profile(
        &self,
        profile: &std::path::Path,
        session_id: &str,
        baseline: crate::agents::antigravity_transcript::TranscriptBaseline,
        error: &PromptError,
    ) -> StreamEofAction {
        let diagnosis = crate::agents::antigravity_transcript::inspect_session_eof_steps(
            profile, session_id, baseline,
        )
        .unwrap_or_default();
        self.diagnose_and_record_stream_eof(session_id, error, &diagnosis)
    }

    /// Record an intervening checkpoint for `session_id`, resetting its pre-model EOF streak.
    pub fn note_checkpoint(&self, session_id: &str, checkpoint_marker: Option<u64>) {
        self.eof_tracker
            .note_checkpoint(session_id, checkpoint_marker);
    }

    /// Clear any pre-model stream EOF streak for `session_id`.
    pub fn reset_stream_eof_streak(&self, session_id: &str) {
        self.eof_tracker.reset(session_id);
    }

    /// Current consecutive pre-model stream EOF count for `session_id`.
    pub fn consecutive_pre_model_eofs(&self, session_id: &str) -> u32 {
        self.eof_tracker.consecutive_count(session_id)
    }
}

/// Structured mid-turn failure classes for Antigravity (`agy`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AntigravityMidTurnFailure {
    /// Transient gRPC / HTTP2 / transport stream drop mid-turn.
    TransientTransportDrop { reason: String },
    /// Two consecutive pre-model `STREAM_READING_EOF` drops with no intervening checkpoint;
    /// retires the session so the next turn rotates to a fresh `session/new`.
    RepeatedPreModelStreamEof {
        consecutive_eofs: u32,
        reason: String,
    },
    /// Rate limit / quota exhaustion carrying an optional `quotaResetTimeStamp`.
    QuotaExhausted {
        reset_timestamp: Option<String>,
        message: String,
    },
    /// The organization's policy, the license or the billing region does not allow the model. Trying
    /// again cannot help.
    ModelUnavailable { message: String },
    /// The model has no free capacity for anyone. It passes, and is no use of the account's quota.
    ModelCapacityExhausted { message: String },
    /// This machine does not trust the server's certificate. Trying again cannot help.
    TlsVerificationFailed { message: String },
    /// Corrupted or mismatched thought/thinking signature requiring a fresh session.
    CorruptedThinkingSignature { message: String },
    /// The history ends in a tool call without its result.
    AbandonedToolTurn { message: String },
    /// The history, or the message alone, does not fit the context window. `replay_id` names the
    /// message, so sending it again is recognised ([history::replay_id]).
    ContextOverflow { replay_id: Option<String> },
}

/// Recovery decision returned by [`classify_prompt_error_with_secrets`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityRecoveryPlan {
    pub failure: AntigravityMidTurnFailure,
    /// Whether the ACP process should be restarted after settling the failed turn.
    pub restart_process: bool,
    /// Whether the active `session_id` must be retired so the next turn opens `session/new`.
    pub retire_session: bool,
    /// Optional structured, secret-scrubbed user-facing message overriding the raw RPC error text.
    pub user_message: Option<String>,
    /// Validated RFC 3339 reset timestamp for `EngineEvent::UsageLimited` (only when well-formed).
    pub usage_limit_reset_at: Option<String>,
}

/// Classifies an Antigravity `session/prompt` JSON-RPC error with default secret scrubbing.
pub fn classify_prompt_error(error: &PromptError) -> Option<AntigravityRecoveryPlan> {
    classify_prompt_error_with_secrets(error, &[])
}

/// Classifies an Antigravity `session/prompt` JSON-RPC error, scrubbing session-specific
/// `extra_secrets` in addition to standard credential redaction.
pub fn classify_prompt_error_with_secrets(
    error: &PromptError,
    extra_secrets: &[String],
) -> Option<AntigravityRecoveryPlan> {
    classify_prompt_error_for(error, None, extra_secrets)
}

/// [classify_prompt_error_with_secrets] for the message `replay_id`.
pub(crate) fn classify_prompt_error_for(
    error: &PromptError,
    replay_id: Option<&str>,
    extra_secrets: &[String],
) -> Option<AntigravityRecoveryPlan> {
    // Sign-in required always takes priority so auth recovery is never shadowed.
    if antigravity_auth::is_sign_in_required(error.code, &error.message) {
        return None;
    }

    let safe_msg =
        sanitize_error_text(bounded_slice(&error.message, MAX_SCAN_BYTES), extra_secrets);
    let lower = error_text(error, extra_secrets).to_ascii_lowercase();

    if is_corrupted_thinking_signature(&lower) {
        return Some(AntigravityRecoveryPlan {
            failure: AntigravityMidTurnFailure::CorruptedThinkingSignature {
                message: safe_msg,
            },
            restart_process: true,
            retire_session: true,
            user_message: Some(
                "Antigravity hit a corrupted thinking signature in this session. The poisoned session was retired; send your message again to continue in a fresh session."
                    .to_owned(),
            ),
            usage_limit_reset_at: None,
        });
    }

    // Before the quota and the dropped stream, whose status and words these share.
    if let Some(plan) = service_failures::classify(error, extra_secrets) {
        return Some(plan);
    }

    let credits_depleted = is_credits_depleted(&lower);
    if credits_depleted
        || error.code == crate::usage_limit::ACP_QUOTA_EXCEEDED_CODE
        || is_quota_exhausted(&lower)
    {
        let reset_timestamp = error
            .data
            .as_ref()
            .and_then(|d| extract_timestamp_from_json(d, 0, &mut { MAX_JSON_NODES }))
            .or_else(|| extract_timestamp_from_text(&error.message))
            .or_else(|| {
                data_strings(error)
                    .iter()
                    .find_map(|s| extract_timestamp_from_text(s))
            })
            .and_then(|raw| sanitize_timestamp(&raw, extra_secrets));

        let usage_limit_reset_at = reset_timestamp
            .as_deref()
            .filter(|ts| is_valid_rfc3339_timestamp(ts))
            .map(str::to_owned);

        let user_message = match usage_limit_reset_at.as_deref() {
            Some(ts) if credits_depleted => format!(
                "Antigravity AI credits are used up (resets at {ts}). Add credits, wait until reset or switch models before retrying."
            ),
            None if credits_depleted => "Antigravity AI credits are used up. Add credits or switch models before retrying."
                .to_owned(),
            Some(ts) => format!(
                "Antigravity quota or rate limit reached (resets at {ts}). Wait until reset or switch models before retrying."
            ),
            None => "Antigravity quota or rate limit reached. Wait a moment or switch models before retrying."
                .to_owned(),
        };

        return Some(AntigravityRecoveryPlan {
            failure: AntigravityMidTurnFailure::QuotaExhausted {
                reset_timestamp,
                message: safe_msg,
            },
            restart_process: false,
            retire_session: false,
            user_message: Some(user_message),
            usage_limit_reset_at,
        });
    }

    if !eof_diagnosis::has_http_api_error_body(error) && is_transient_transport_drop(&lower, true) {
        let detail = if safe_msg.is_empty() {
            "transport stream interrupted".to_owned()
        } else {
            truncate_chars(&safe_msg, 240)
        };
        return Some(AntigravityRecoveryPlan {
            failure: AntigravityMidTurnFailure::TransientTransportDrop {
                reason: detail.clone(),
            },
            restart_process: true,
            retire_session: false,
            user_message: Some(format!(
                "Antigravity's connection dropped mid-turn ({detail}). The local agent process will restart on your next retry."
            )),
            usage_limit_reset_at: None,
        });
    }

    // Last: a limit or a dropped stream leaves the session as it was.
    history::classify(error, replay_id, extra_secrets)
}

/// Classify an Antigravity `session/prompt` error together with local transcript step state,
/// applying the stateful 2-EOF rotation policy when the failure is a genuine `STREAM_READING_EOF`.
pub fn classify_prompt_error_with_eof_diagnosis(
    session_id: &str,
    error: &PromptError,
    diagnosis: &crate::agents::antigravity_transcript::TranscriptStepDiagnosis,
    retired: &RetiredSessions,
    replay_id: Option<&str>,
    extra_secrets: &[String],
) -> Option<AntigravityRecoveryPlan> {
    if antigravity_auth::is_sign_in_required(error.code, &error.message) {
        return None;
    }
    let action = retired.diagnose_and_record_stream_eof(session_id, error, diagnosis);
    if matches!(
        action,
        StreamEofAction::NotApplicable {
            kind: StreamEofKind::HttpErrorQuotingEof
        }
    ) {
        // Respect both error-level and transcript-level HTTP API error vetoes; never fall back
        // into stateless TransientTransportDrop classification.
        return None;
    }
    if let Some(plan) = plan_for_stream_eof_action(error, action, extra_secrets) {
        return Some(plan);
    }
    classify_prompt_error_for(error, replay_id, extra_secrets)
}

/// What an Antigravity prompt error says about the account in Antigravity's own words, which the shared
/// markers of [goat2_engine_api::AccountSignal] do not know: a sign-in that ended for good, or spent AI
/// credits. None for anything else, a bare 401 or 403 included: Antigravity answers those for passing
/// trouble too.
pub(crate) fn account_error_code(error: &PromptError) -> Option<AccountErrorCode> {
    let lower = error_text(error, &[]).to_ascii_lowercase();
    if is_sign_in_revoked(&lower) {
        Some(AccountErrorCode::CredentialsRevoked)
    } else if is_credits_depleted(&lower) {
        Some(AccountErrorCode::CreditsDepleted)
    } else {
        None
    }
}

fn data_strings(error: &PromptError) -> Vec<String> {
    let mut strings = Vec::new();
    if let Some(data) = error.data.as_ref() {
        let mut budget = MAX_JSON_NODES;
        crate::usage_limit::collect_json_strings(data, 0, &mut budget, &mut strings);
    }
    strings
}

/// The error's message and every string of its data, scrubbed and bounded.
fn error_text(error: &PromptError, extra_secrets: &[String]) -> String {
    let message = sanitize_error_text(bounded_slice(&error.message, MAX_SCAN_BYTES), extra_secrets);
    let strings = data_strings(error);
    if strings.is_empty() {
        return message;
    }
    let data = sanitize_error_text(
        bounded_slice(&strings.join(" "), MAX_SCAN_BYTES),
        extra_secrets,
    );
    format!("{message} {data}")
}

/// Returns true when `text` reports a corrupted/invalid thinking or thought signature failure.
pub fn is_corrupted_thinking_signature_text(text: &str) -> bool {
    let lower = bounded_slice(text, MAX_SCAN_BYTES).to_ascii_lowercase();
    is_corrupted_thinking_signature(&lower)
}

/// Classifies a single Antigravity stderr line into an actionable [`StderrLine`] directive.
pub fn classify_stderr_line(line: &str) -> StderrLine {
    classify_stderr_line_with_secrets(line, &[])
}

/// Classifies a single Antigravity stderr line, scrubbing `extra_secrets` before any truncation
/// or surfacing of failure messages.
///
/// Only error/fatal stderr lines are eligible to fail the live process. Quota exhaustion is
/// intentionally NOT failed from stderr so `session/prompt` settles it cleanly with
/// `EngineEvent::UsageLimited` without killing the process or bypassing steer rollback.
pub fn classify_stderr_line_with_secrets(line: &str, extra_secrets: &[String]) -> StderrLine {
    let bounded = bounded_slice(line, MAX_SCAN_BYTES);
    if crate::engine::quota::is_benign_summary_log_line(bounded) {
        return StderrLine::Ignore;
    }
    let safe = sanitize_error_text(bounded, extra_secrets);
    if safe.is_empty() || !is_error_severity_stderr_line(bounded) {
        return StderrLine::Ignore;
    }
    let lower = safe.to_ascii_lowercase();

    if is_corrupted_thinking_signature(&lower) {
        return StderrLine::FailAndRetire(
            "Antigravity hit a corrupted thinking signature in this session. The poisoned session was retired; send your message again to continue in a fresh session."
                .to_owned(),
        );
    }

    if !eof_diagnosis::has_http_api_error_body_text(&safe)
        && is_transient_transport_drop(&lower, false)
    {
        return StderrLine::Fail(service_failures::fatal_line_message(&safe, extra_secrets).unwrap_or_else(|| {
            let detail = truncate_chars(&safe, 240);
            format!(
                "Antigravity's connection dropped mid-turn ({detail}). The local agent process will restart on your next retry."
            )
        }));
    }

    StderrLine::Ignore
}

fn is_glog_severity_prefix(trimmed: &str, severities: &[u8]) -> bool {
    let bytes = trimmed.as_bytes();
    bytes.len() >= 6
        && severities.contains(&bytes[0])
        && bytes[1..5].iter().all(u8::is_ascii_digit)
        && bytes[5] == b' '
}

fn is_error_severity_stderr_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    // Never fail a healthy process on glog INFO/WARN/DEBUG lines.
    if is_glog_severity_prefix(trimmed, b"IWD") {
        return false;
    }
    if is_glog_severity_prefix(trimmed, b"EF") {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("info:")
        || lower.starts_with("info ")
        || lower.starts_with("[info]")
        || lower.starts_with("debug:")
        || lower.starts_with("debug ")
        || lower.starts_with("[debug]")
        || lower.starts_with("warn:")
        || lower.starts_with("warning:")
        || lower.starts_with("[warn]")
    {
        return false;
    }
    const ERROR_PREFIXES: &[&str] = &[
        "error:",
        "[error]",
        "fatal:",
        "[fatal]",
        "panic:",
        "thread '",
        "unhandled",
        "rpc error",
        "agent run failed",
        "stream failed",
        "transport failed",
    ];
    ERROR_PREFIXES.iter().any(|marker| lower.contains(marker))
}

fn is_corrupted_thinking_signature(lower: &str) -> bool {
    const SIGNATURE_MARKERS: &[&str] = &[
        "thought_signature",
        "thought signature",
        "thoughtsignature",
        "thinking_signature",
        "thinking signature",
        "thinkingsignature",
    ];
    const FAILURE_CONTEXT: &[&str] = &[
        "invalid",
        "corrupt",
        "mismatch",
        "missing",
        "malformed",
        "failed",
        "rejected",
        "bad",
        "error",
        "expired",
        "unexpected",
        "cannot verify",
        "verification",
    ];
    if SIGNATURE_MARKERS.iter().any(|m| lower.contains(m))
        && FAILURE_CONTEXT.iter().any(|c| lower.contains(c))
    {
        return true;
    }
    (lower.contains("corrupted signature") || lower.contains("signature mismatch"))
        && (lower.contains("thought")
            || lower.contains("thinking")
            || lower.contains("conversation")
            || lower.contains("history"))
}

fn is_quota_exhausted(lower: &str) -> bool {
    const MARKERS: &[&str] = &[
        "resource_exhausted",
        "quota_exhausted",
        "quota exhausted",
        "quota exceeded",
        // Some quota stops (for example a third-party model's quota) arrive as a bare -32603 whose
        // text says only "quota reached", with no 429 or RESOURCE_EXHAUSTED.
        "quota reached",
        "model quota",
        "too many requests",
        "rate_limit_exceeded",
        "ratelimitexceeded",
        "quotaresettimestamp",
        "quota_reset_timestamp",
    ];
    if MARKERS
        .iter()
        .chain(answer::LIMITS)
        .any(|m| lower.contains(m))
    {
        return true;
    }
    has_http_429_marker(lower)
        || (lower.contains("rate limit")
            && (lower.contains("exceed")
                || lower.contains("reach")
                || lower.contains("exhaust")
                || lower.contains("retry")))
}

/// Whether the account's AI credits, which pay for use past the plan quota, are spent.
fn is_credits_depleted(lower: &str) -> bool {
    const SPENT: &[&str] = &[
        "out of ai credits",
        "credits depleted",
        "credit limit",
        // The reason agy 1.6.4 names in the error's details.
        "insufficient_g1_credits_balance",
    ];
    // agy 1.6.4 says these of the setting that lets it spend credits.
    const SETTING: &[&str] = &["ai credits are on", "enable ai credits"];
    if SPENT.iter().any(|m| lower.contains(m)) {
        return true;
    }
    // A plan quota's stop can offer the credits as the way on.
    names_ai_credits(lower)
        && !SETTING.iter().any(|m| lower.contains(m))
        && !is_quota_exhausted(lower)
}

/// "ai credits" as words of their own: "xai credits" are another provider's.
fn names_ai_credits(lower: &str) -> bool {
    lower.match_indices("ai credits").any(|(at, _)| {
        !lower[..at]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric)
    })
}

/// Whether the text says that the sign-in itself ended, which no retry can mend.
fn is_sign_in_revoked(lower: &str) -> bool {
    if lower.contains("invalid_grant") {
        return true;
    }
    // Plain sentences that a tool's or an MCP server's own sign-in fails with too.
    !quotes_a_tool(lower)
        && (lower.contains("token has been expired or revoked")
            // The usage page's own text; the account still works.
            || (lower.contains("please sign in")
                && !lower.contains("sign in to view account usage")))
}

/// Whether the text names a tool or an MCP server, whose own failure it can then repeat.
pub(crate) fn quotes_a_tool(lower: &str) -> bool {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| matches!(word, "mcp" | "tool"))
}

fn has_http_429_marker(lower: &str) -> bool {
    const HTTP_429_MARKERS: &[&str] = &[
        "http 429",
        "http/1.1 429",
        "http/2 429",
        "status 429",
        "status: 429",
        "status=429",
        "statuscode 429",
        "statuscode: 429",
        "status_code 429",
        "status_code: 429",
        "code 429",
        "code: 429",
        "code=429",
        "error 429",
        "429 too many",
        "429 resource_exhausted",
    ];
    HTTP_429_MARKERS.iter().any(|m| lower.contains(m))
}

fn is_transient_transport_drop(lower: &str, include_goaway: bool) -> bool {
    const MARKERS: &[&str] = &[
        "stream_reading_eof",
        "rst_stream",
        "stream closed",
        "stream reset",
        "stream terminated",
        "transport closing",
        "transport is closing",
        "connection reset",
        "connection dropped",
        "broken pipe",
        "unexpected eof",
        "early eof",
        "eof while reading",
        "h2 protocol error",
        "http2 error",
        "grpc unavailable",
        "status::unavailable",
        "channel closed",
        "error reading a body from connection",
        "stream ended unexpectedly",
    ];
    MARKERS.iter().any(|m| lower.contains(m)) || (include_goaway && lower.contains("goaway"))
}

fn bounded_slice(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

fn extract_timestamp_from_json(value: &Value, depth: usize, budget: &mut usize) -> Option<String> {
    if depth > MAX_JSON_DEPTH || *budget == 0 {
        return None;
    }
    *budget -= 1;
    const TIMESTAMP_KEYS: &[&str] = &[
        "quotaResetTimeStamp",
        "quota_reset_timestamp",
        "quotaResetAt",
        "resetAt",
        "reset_at",
    ];
    match value {
        Value::Object(map) => {
            for key in TIMESTAMP_KEYS {
                if let Some(s) = map.get(*key).and_then(Value::as_str)
                    && !s.trim().is_empty()
                {
                    return Some(s.trim().to_owned());
                }
            }
            for v in map.values() {
                if let Some(found) = extract_timestamp_from_json(v, depth + 1, budget) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => {
            for item in items {
                if let Some(found) = extract_timestamp_from_json(item, depth + 1, budget) {
                    return Some(found);
                }
            }
            None
        }
        Value::String(text) => extract_timestamp_from_text(text),
        _ => None,
    }
}

fn extract_timestamp_from_text(text: &str) -> Option<String> {
    let bounded = bounded_slice(text, MAX_SCAN_BYTES);
    let lower = bounded.to_ascii_lowercase();
    const KEYS: &[&str] = &[
        "quotaresettimestamp",
        "quota_reset_timestamp",
        "quotaresetat",
        "resetat",
        "reset_at",
    ];
    for key in KEYS {
        if let Some(pos) = lower.find(key) {
            let after_key = &bounded[pos + key.len()..];
            let trimmed = after_key.trim_start_matches([' ', ':', '=', '"', '\'']);
            let end = trimmed
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '}' | ')' | ']')
                })
                .unwrap_or(trimmed.len());
            let candidate = trimmed[..end].trim();
            if !candidate.is_empty() {
                return Some(candidate.to_owned());
            }
        }
    }
    None
}

fn sanitize_timestamp(raw: &str, extra_secrets: &[String]) -> Option<String> {
    let scrubbed = sanitize_error_text(raw, extra_secrets);
    let cleaned: String = scrubbed
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TIMESTAMP_LEN)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed.contains("[redacted]") {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Strict RFC 3339 timestamp validator (`YYYY-MM-DDTHH:MM:SS(.frac)?(Z|[+-]HH:MM)`).
pub(crate) fn is_valid_rfc3339_timestamp(s: &str) -> bool {
    let bytes = s.as_bytes();
    (20..=40).contains(&bytes.len())
        && bytes[16] == b':'
        && &bytes[0..4] >= b"1970".as_slice()
        && &bytes[11..13] != b"24"
        && goat2_usage::time::parse_rfc3339_ms(s).is_some()
}

#[cfg(test)]
mod tests;
