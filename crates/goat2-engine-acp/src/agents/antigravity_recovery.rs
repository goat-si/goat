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
pub(crate) mod history;
pub(crate) mod service_failures;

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
}

/// Structured mid-turn failure classes for Antigravity (`agy`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AntigravityMidTurnFailure {
    /// Transient gRPC / HTTP2 / transport stream drop mid-turn.
    TransientTransportDrop { reason: String },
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
    if credits_depleted || is_quota_exhausted(&lower) {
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

    if is_transient_transport_drop(&lower, true) {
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
        collect_json_strings(data, 0, &mut budget, &mut strings);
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

    if is_transient_transport_drop(&lower, false) {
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

fn collect_json_strings(value: &Value, depth: usize, budget: &mut usize, out: &mut Vec<String>) {
    if depth > MAX_JSON_DEPTH || *budget == 0 {
        return;
    }
    *budget -= 1;
    match value {
        Value::String(s) if !s.trim().is_empty() => {
            out.push(bounded_slice(s, 1024).to_owned());
        }
        Value::String(_) => {}
        Value::Array(items) => {
            for item in items {
                if *budget == 0 {
                    break;
                }
                collect_json_strings(item, depth + 1, budget, out);
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                if *budget == 0 {
                    break;
                }
                collect_json_strings(v, depth + 1, budget, out);
            }
        }
        _ => {}
    }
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

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap =
                (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
            if leap { 29 } else { 28 }
        }
        _ => 0,
    }
}

/// Strict zero-dependency RFC 3339 timestamp validator (`YYYY-MM-DDTHH:MM:SS(.frac)?(Z|[+-]HH:MM)`).
pub(crate) fn is_valid_rfc3339_timestamp(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < 20 || bytes.len() > 40 || !bytes.is_ascii() {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<u32> {
        let slice = bytes.get(range)?;
        if !slice.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(slice).ok()?.parse::<u32>().ok()
    };
    let Some(year) = digits(0..4) else {
        return false;
    };
    let Some(month) = digits(5..7) else {
        return false;
    };
    let Some(day) = digits(8..10) else {
        return false;
    };
    let Some(hour) = digits(11..13) else {
        return false;
    };
    let Some(minute) = digits(14..16) else {
        return false;
    };
    let Some(second) = digits(17..19) else {
        return false;
    };
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return false;
    }
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return false;
    }
    let mut idx = 19;
    if bytes.get(idx) == Some(&b'.') {
        idx += 1;
        let frac_start = idx;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx == frac_start {
            return false;
        }
    }
    match bytes.get(idx) {
        Some(b'Z' | b'z') => idx + 1 == bytes.len(),
        Some(b'+' | b'-') => {
            if idx + 6 != bytes.len() || bytes.get(idx + 3) != Some(&b':') {
                return false;
            }
            let Some(oh) = digits(idx + 1..idx + 3) else {
                return false;
            };
            let Some(om) = digits(idx + 4..idx + 6) else {
                return false;
            };
            oh <= 23 && om <= 59
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn prompt_err(code: i32, message: &str, data: Option<Value>) -> PromptError {
        PromptError {
            code,
            message: message.to_owned(),
            data,
        }
    }

    #[test]
    fn classifies_transient_transport_drop_and_requests_restart_without_retiring_session() {
        let err = prompt_err(
            -32603,
            "stream closed: HTTP2 error RST_STREAM before response completed",
            None,
        );
        let plan = classify_prompt_error(&err).expect("should classify transport drop");
        assert!(matches!(
            plan.failure,
            AntigravityMidTurnFailure::TransientTransportDrop { .. }
        ));
        assert!(plan.restart_process);
        assert!(!plan.retire_session);
        assert!(plan.usage_limit_reset_at.is_none());
        assert!(
            plan.user_message
                .as_deref()
                .unwrap_or_default()
                .contains("connection dropped mid-turn")
        );
    }

    #[test]
    fn classifies_quota_exhausted_with_nested_timestamp_without_restart_even_on_internal_code() {
        let err = prompt_err(
            -32603,
            "RESOURCE_EXHAUSTED: model quota reached",
            Some(json!({
                "details": [
                    { "quotaResetTimeStamp": "2026-12-13T04:30:00Z" }
                ]
            })),
        );
        let plan = classify_prompt_error(&err).expect("should classify quota exhausted");
        assert_eq!(
            plan.failure,
            AntigravityMidTurnFailure::QuotaExhausted {
                reset_timestamp: Some("2026-12-13T04:30:00Z".into()),
                message: "RESOURCE_EXHAUSTED: model quota reached".into(),
            }
        );
        assert!(
            !plan.restart_process,
            "quota errors must not thrash restarts even on -32603"
        );
        assert!(!plan.retire_session);
        assert_eq!(
            plan.usage_limit_reset_at.as_deref(),
            Some("2026-12-13T04:30:00Z")
        );
        assert!(
            plan.user_message
                .as_deref()
                .unwrap_or_default()
                .contains("2026-12-13T04:30:00Z")
        );
    }

    #[test]
    fn extracts_inline_quota_timestamp_and_rejects_malformed_rfc3339_for_usage_limited_event() {
        let ok_err = prompt_err(
            -32603,
            r#"429 Too Many Requests: {"quotaResetTimeStamp":"2026-12-13T05:00:00+09:00"}"#,
            None,
        );
        let ok_plan = classify_prompt_error(&ok_err).expect("inline quota timestamp");
        assert_eq!(
            ok_plan.usage_limit_reset_at.as_deref(),
            Some("2026-12-13T05:00:00+09:00")
        );

        let bad_ts_err = prompt_err(
            -32603,
            "429 Too Many Requests: quotaResetTimeStamp=not-a-valid-date",
            None,
        );
        let bad_plan = classify_prompt_error(&bad_ts_err).expect("still classifies quota");
        assert_eq!(
            bad_plan.usage_limit_reset_at, None,
            "malformed timestamps must not be emitted as UsageLimited.reset_at"
        );
        assert!(
            !bad_plan
                .user_message
                .as_deref()
                .unwrap_or_default()
                .contains("not-a-valid-date"),
            "malformed reset_timestamp must not be interpolated into user_message"
        );

        assert!(!is_valid_rfc3339_timestamp("2026-02-31T00:00:00Z"));
        assert!(!is_valid_rfc3339_timestamp("2026-04-31T00:00:00Z"));
        assert!(is_valid_rfc3339_timestamp("2024-02-29T00:00:00Z"));
        assert!(!is_valid_rfc3339_timestamp("2025-02-29T00:00:00Z"));
    }

    #[test]
    fn classifies_corrupted_thinking_signature_and_retires_session() {
        let err = prompt_err(
            -32603,
            "Invalid thought signature in conversation history (thinking signature mismatch)",
            None,
        );
        let plan = classify_prompt_error(&err).expect("should classify corrupted signature");
        assert!(matches!(
            plan.failure,
            AntigravityMidTurnFailure::CorruptedThinkingSignature { .. }
        ));
        assert!(plan.restart_process);
        assert!(plan.retire_session);
        assert!(
            plan.user_message
                .as_deref()
                .unwrap_or_default()
                .contains("corrupted thinking signature")
        );

        // Echoed JSON key without any failure/corruption context must NOT falsely retire a session.
        let benign_key_err = prompt_err(
            -32602,
            "invalid parameter",
            Some(json!({"thoughtSignature": ""})),
        );
        assert!(
            classify_prompt_error(&benign_key_err).is_none(),
            "benign JSON field key must not trigger CorruptedThinkingSignature"
        );
    }

    #[test]
    fn auth_required_errors_take_precedence_over_recovery_classifier() {
        let err = prompt_err(-32000, "Authentication required", None);
        assert!(classify_prompt_error(&err).is_none());
    }

    #[test]
    fn ignores_ordinary_non_recovery_prompt_errors() {
        let err = prompt_err(-32602, "invalid parameter: prompt text was empty", None);
        assert!(classify_prompt_error(&err).is_none());
    }

    #[test]
    fn stderr_classifier_gates_severity_ignores_quota_and_benign_logs_and_retires_corrupt_sig() {
        assert!(matches!(
            classify_stderr_line("ERROR: grpc unavailable: transport closing"),
            StderrLine::Fail(_)
        ));
        assert!(matches!(
            classify_stderr_line(
                "E1213 10:00:00.000000 12345 stream.cc:88] invalid thought signature"
            ),
            StderrLine::FailAndRetire(_)
        ));
        // Quota stderr lines must be ignored so session/prompt emits UsageLimited without killing.
        assert_eq!(
            classify_stderr_line(
                "E1213 10:00:00.000000 12345 rpc.cc:12] RESOURCE_EXHAUSTED quotaResetTimeStamp=2026-12-13T06:00:00Z"
            ),
            StderrLine::Ignore
        );
        // Benign INFO/WARN/DEBUG lines mentioning 429, GOAWAY, or thought_signature must be ignored.
        assert_eq!(
            classify_stderr_line("I1213 10:00:00.000000 429 foo.rs:429] sent 429 bytes"),
            StderrLine::Ignore
        );
        assert_eq!(
            classify_stderr_line("WARN: HTTP/2 GOAWAY received, reconnecting"),
            StderrLine::Ignore
        );
        assert_eq!(
            classify_stderr_line("DEBUG: attached thought_signature to turn request"),
            StderrLine::Ignore
        );
        assert_eq!(classify_stderr_line("INFO ready"), StderrLine::Ignore);

        // Fatal HARNESS_FAILURE_LOG carrying a corrupted thought signature upgrades to FailAndRetire.
        use crate::flavor::AcpFlavor;
        let flavor = crate::agents::antigravity::Antigravity::default();
        assert!(matches!(
            flavor.stderr_line_with_secrets(
                "E1213 10:00:00.000000 1234 local_connection.py:88] harness stderr: Agent run failed: Invalid thought signature",
                &[]
            ),
            StderrLine::FailAndRetire(_)
        ));
    }

    #[test]
    fn recovery_classifier_scrubs_secrets_and_extra_session_secrets_before_truncation() {
        let extra = vec!["my-opaque-mcp-token-xyz".to_owned()];
        let err = prompt_err(
            -32603,
            "stream closed: Authorization: Bearer sk-secret-1234567890abcdef token=my-opaque-mcp-token-xyz",
            None,
        );
        let plan = classify_prompt_error_with_secrets(&err, &extra).expect("transport drop");
        let msg = plan.user_message.unwrap_or_default();
        assert!(!msg.contains("sk-secret-1234567890abcdef"), "{msg}");
        assert!(!msg.contains("my-opaque-mcp-token-xyz"), "{msg}");

        // Place the opaque secret straddling char 240 so pre-truncation redaction is proven.
        let padding = "x".repeat(205);
        let long_stderr = format!("ERROR: stream reset {padding} my-opaque-mcp-token-xyz tail");
        let stderr = classify_stderr_line_with_secrets(&long_stderr, &extra);
        let StderrLine::Fail(smsg) = stderr else {
            panic!("expected StderrLine::Fail, got {stderr:?}");
        };
        assert!(
            !smsg.contains("my-opaque-mcp-token"),
            "partial secret leaked: {smsg}"
        );
    }

    #[test]
    fn retired_sessions_is_shared_on_clone_and_bounded() {
        let retired = RetiredSessions::default();
        let cloned = retired.clone();
        retired.retire("sess-corrupt-1");
        assert!(cloned.is_retired("sess-corrupt-1"));
        assert!(!cloned.is_retired("sess-clean-1"));

        for i in 0..(MAX_RETIRED_SESSIONS + 5) {
            retired.retire(&format!("sess-fill-{i}"));
        }
        assert!(
            !retired.is_retired("sess-corrupt-1"),
            "oldest retired session must be evicted once capacity is exceeded"
        );
        assert!(retired.is_retired(&format!("sess-fill-{}", MAX_RETIRED_SESSIONS + 4)));
    }

    #[test]
    fn quota_reached_without_429_or_resource_exhausted_classifies_as_quota_without_restart() {
        for message in [
            "third-party quota reached",
            "5-hour usage limit reached",
            "Internal error: Individual quota reached, resets in about 128 h",
        ] {
            let err = prompt_err(-32603, message, None);
            let plan = classify_prompt_error(&err)
                .unwrap_or_else(|| panic!("{message:?} must classify as quota exhausted"));
            assert_eq!(
                plan.failure,
                AntigravityMidTurnFailure::QuotaExhausted {
                    reset_timestamp: None,
                    message: message.into(),
                },
                "{message:?}"
            );
            assert!(
                !plan.restart_process,
                "{message:?}: a quota stop must not restart the agent process on -32603"
            );
            assert!(!plan.retire_session, "{message:?}");
            assert_eq!(plan.usage_limit_reset_at, None, "{message:?}");
        }

        // The marker may also arrive only in error.data.
        let data_only = prompt_err(
            -32603,
            "Internal error",
            Some(json!({ "reason": "third-party quota reached" })),
        );
        assert!(matches!(
            classify_prompt_error(&data_only).map(|plan| plan.failure),
            Some(AntigravityMidTurnFailure::QuotaExhausted { .. })
        ));
    }

    #[test]
    fn unrelated_internal_errors_stay_unclassified() {
        for message in [
            "Internal error",
            "Internal error: unexpected nil pointer in tool dispatcher",
            "Internal error: failed to read quota settings file",
            "Internal error: target reached end of input",
            "Internal error: disk usage limit reached",
        ] {
            let err = prompt_err(-32603, message, None);
            assert!(
                classify_prompt_error(&err).is_none(),
                "{message:?} must keep the default -32603 restart path"
            );
        }
    }

    #[test]
    fn spent_ai_credits_are_a_usage_limit_that_names_the_credits() {
        for (message, data) in [
            ("Out of AI credits", None),
            (
                "Internal error: AI credits are required for this model",
                None,
            ),
            ("Organization prepaid AI credits are empty", None),
            ("Your credits depleted before the turn finished", None),
            ("Credit limit reached for this billing period", None),
            (
                "Internal error",
                Some(json!({"details": [{"reason": "INSUFFICIENT_G1_CREDITS_BALANCE"}]})),
            ),
        ] {
            let err = prompt_err(-32603, message, data);
            let plan = classify_prompt_error(&err)
                .unwrap_or_else(|| panic!("{message:?} must be a usage limit"));
            assert!(
                matches!(
                    plan.failure,
                    AntigravityMidTurnFailure::QuotaExhausted { .. }
                ),
                "{message:?}: {plan:?}"
            );
            assert!(!plan.restart_process && !plan.retire_session, "{message:?}");
            assert!(
                plan.user_message
                    .as_deref()
                    .is_some_and(|m| m.contains("AI credits")),
                "{message:?}: {plan:?}"
            );
            assert_eq!(
                account_error_code(&err),
                Some(AccountErrorCode::CreditsDepleted),
                "{message:?}"
            );
        }
        let with_reset = prompt_err(
            -32603,
            "Out of AI credits",
            Some(json!({"quotaResetTimeStamp": "2026-12-28T00:00:00Z"})),
        );
        assert_eq!(
            classify_prompt_error(&with_reset)
                .and_then(|plan| plan.usage_limit_reset_at)
                .as_deref(),
            Some("2026-12-28T00:00:00Z")
        );
    }

    #[test]
    fn a_plan_quota_that_only_offers_ai_credits_stays_a_quota_stop() {
        let err = prompt_err(
            -32603,
            "Model quota reached. Turn on AI credits to keep going.",
            None,
        );
        let plan = classify_prompt_error(&err).expect("a quota stop");
        assert!(
            !plan.user_message.unwrap_or_default().contains("AI credits"),
            "the plan quota ended, not the credits"
        );
        assert_eq!(account_error_code(&err), None);
        // Another provider's credits, and agy's own notes about the setting, are no exhaustion.
        for message in [
            "billing export failed: xai credits report missing",
            "AI credits are on. Send your message again to continue.",
            "Failed to enable AI credits: request timed out",
        ] {
            let err = prompt_err(-32603, message, None);
            assert_eq!(classify_prompt_error(&err), None, "{message:?}");
            assert_eq!(account_error_code(&err), None, "{message:?}");
        }
    }

    #[test]
    fn only_a_stated_revocation_closes_the_sign_in() {
        for (message, data) in [
            ("oauth2: invalid_grant", None),
            ("Token has been expired or revoked.", None),
            ("HTTP 401: Please sign in again to continue", None),
            (
                "Internal error",
                Some(json!({"error": {"error_description": "Token has been expired or revoked."}})),
            ),
        ] {
            assert_eq!(
                account_error_code(&prompt_err(-32603, message, data)),
                Some(AccountErrorCode::CredentialsRevoked),
                "{message:?}"
            );
        }
        for message in [
            "HTTP 401 Unauthorized",
            "403 forbidden",
            "Authentication required",
            "Please sign in to view account usage",
            "MCP server drive failed: Token has been expired or revoked.",
            "tool web_fetch failed: please sign in",
        ] {
            assert_eq!(
                account_error_code(&prompt_err(-32603, message, None)),
                None,
                "{message:?}"
            );
        }
    }
}
