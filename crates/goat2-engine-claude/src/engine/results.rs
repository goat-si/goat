//! Turn outcomes and failure text from Claude result and api_retry messages, and the signed-out message.

use super::*;

const BILLING_GUIDANCE: &str = "Claude API billing blocked this request. Check your configured provider's balance and billing settings, then try again. If you connect directly to Anthropic, check your API credits in the Anthropic Console under Plans & Billing.";

const SCHEMA_ENFORCEMENT_FAILED: &str = "schema_enforcement_failed";

fn is_credit_balance_error(text: &str) -> bool {
    text.starts_with("Your credit balance is too low to access the Anthropic API.")
        || matches!(
            text,
            "Credit balance is too low" | "Credit balance is too low."
        )
}

pub(super) fn is_billing_failure(message: &Value, assistant_billing_error: bool) -> bool {
    if message.get("is_error").and_then(Value::as_bool) != Some(true) {
        return false;
    }
    match message.get("api_error_status").and_then(Value::as_u64) {
        Some(402) => true,
        Some(400) | None => {
            assistant_billing_error
                || message
                    .get("result")
                    .and_then(Value::as_str)
                    .is_some_and(is_credit_balance_error)
        }
        _ => false,
    }
}

/// What Claude Code says is used up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum QuotaNotice {
    Usage,
    Credits,
}

/// Longer than any notice.
const MAX_QUOTA_NOTICE_BYTES: usize = 256;

/// The quota notice `text` is, when it is nothing else: "You've hit your session limit · resets
/// 5:20pm (Europe/Berlin)", "Usage limit reached.", "Credit balance is too low".
pub(super) fn quota_notice(text: &str) -> Option<QuotaNotice> {
    let text = text.trim();
    if text.len() > MAX_QUOTA_NOTICE_BYTES || text.contains('\n') {
        return None;
    }
    if is_credit_balance_error(text) {
        return Some(QuotaNotice::Credits);
    }
    let text = text.replace('\u{2019}', "'");
    if matches!(
        text.as_str(),
        "Usage limit reached" | "Usage limit reached."
    ) {
        return Some(QuotaNotice::Usage);
    }
    // One to three words name the limit ("session", "weekly", "Opus weekly").
    let (name, rest) = text
        .strip_prefix("You've hit your ")?
        .split_once(" limit")?;
    let named = (1..=3).contains(&name.split(' ').count())
        && name.split(' ').all(|word| {
            !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        });
    let ends = matches!(rest, "" | ".") || rest.starts_with(" \u{b7} resets ");
    (named && ends).then_some(QuotaNotice::Usage)
}

/// The quota stop Claude Code wrote as an ordinary answer, with the failed result it stands for.
/// Only text the model did not write counts (Claude Code's own messages carry the model
/// "<synthetic>", or the result comes without any message), so a reply that quotes or repeats a
/// notice stays an answer.
pub(super) fn quota_stop(turn: &Turn, message: &Value) -> Option<(QuotaNotice, Value)> {
    if turn.model_quoted_quota
        || !matches!(
            result_outcome(message, turn.interrupted, false, false),
            TurnOutcome::Done
        )
    {
        return None;
    }
    let result = message.get("result").and_then(Value::as_str);
    let text = result
        .filter(|text| !text.trim().is_empty())
        .or(turn.held_text.as_ref().map(|(_, text)| text.as_str()))?
        .trim();
    let notice = quota_notice(text)?;
    let mut failed = message.clone();
    failed["is_error"] = json!(true);
    failed["result"] = json!(text);
    if notice == QuotaNotice::Usage {
        failed["api_error_status"] = json!(429);
    }
    Some((notice, failed))
}

/// What a failed result says about the account. Read only from Claude's own API failures: the text of
/// another failed turn can quote anything.
pub(super) fn account_signal(
    message: &Value,
    auth_failure: bool,
    billing_failure: bool,
    now_ms: i64,
) -> Option<goat2_engine_api::AccountSignal> {
    use goat2_engine_api::{AccountErrorCode, AccountSignal};
    let status = message
        .get("api_error_status")
        .and_then(Value::as_u64)
        .and_then(|s| u16::try_from(s).ok());
    let text = message.get("result").and_then(Value::as_str).unwrap_or("");
    let is_error = message.get("is_error").and_then(Value::as_bool) == Some(true);
    let api_failure =
        status.is_some() || auth_failure || (is_error && text.starts_with("API Error"));
    let read = api_failure
        .then(|| {
            let mut texts = vec![text];
            texts.extend(
                message
                    .get("errors")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            );
            let status = status.or(auth_failure.then_some(401));
            AccountSignal::from_error(status, &texts, None, now_ms)
        })
        .flatten();
    if billing_failure && read.as_ref().is_none_or(|s| s.code.is_none()) {
        return Some(AccountSignal::of(AccountErrorCode::BillingRequired));
    }
    read
}

/// v1 `terminalStatusFromResult` + `providerFailureFromResult` message choice.
pub(super) fn result_outcome(
    message: &Value,
    interrupted: bool,
    usage_limit: bool,
    billing_failure: bool,
) -> TurnOutcome {
    let terminal = message.get("terminal_reason").and_then(Value::as_str);
    if interrupted || matches!(terminal, Some("aborted_tools" | "aborted_streaming")) {
        return TurnOutcome::Interrupted;
    }
    if billing_failure {
        return TurnOutcome::Failed {
            reason: BILLING_GUIDANCE.to_owned(),
        };
    }
    let subtype = message.get("subtype").and_then(Value::as_str).unwrap_or("");
    let is_error = message.get("is_error").and_then(Value::as_bool) == Some(true);
    let status = message.get("api_error_status").and_then(Value::as_u64);
    let errors: Vec<String> = message
        .get("errors")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let listed = errors
        .iter()
        .find(|error| !error.starts_with("[ede_diagnostic]"))
        .cloned();
    if subtype != "success" {
        let joined = errors.join("\n").to_lowercase();
        // A schema failure ends the turn as failed whatever words its error text quotes.
        if terminal != Some(SCHEMA_ENFORCEMENT_FAILED)
            && (joined.contains("interrupt") || joined.contains("cancel"))
        {
            return TurnOutcome::Interrupted;
        }
        return TurnOutcome::Failed {
            reason: listed
                .or_else(|| terminal_error(terminal))
                .unwrap_or_else(|| errors.join("\n"))
                .if_empty(subtype),
        };
    }
    let structured = if status == Some(529) {
        Some("Claude API is overloaded (529). Try again shortly.".to_string())
    } else if status == Some(429) || usage_limit && is_error {
        Some("Claude API rate limit reached. Try again later.".to_string())
    } else {
        terminal_error(terminal)
    };
    if !is_error && structured.is_none() {
        return TurnOutcome::Done;
    }
    let result_text = message
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    TurnOutcome::Failed {
        reason: listed
            .or(structured)
            .unwrap_or(result_text)
            .if_empty("Claude reported an error"),
    }
}

pub(super) trait IfEmpty {
    fn if_empty(self, fallback: &str) -> String;
}

impl IfEmpty for String {
    fn if_empty(self, fallback: &str) -> String {
        if self.trim().is_empty() {
            fallback.to_string()
        } else {
            self
        }
    }
}

/// v1 `terminalResultError` (`ClaudeResultFailure.ts:25-58`).
pub(super) fn terminal_error(reason: Option<&str>) -> Option<String> {
    const CONTEXT_FULL: &str = "Claude stopped: the prompt exceeds the model's context window. Run /compact or start a new thread.";
    Some(
        match reason? {
            "api_error" => "Claude gave up after repeated API errors.",
            "malformed_tool_use_exhausted" => "Claude gave up after repeated malformed tool calls.",
            "budget_exhausted" => "Claude stopped: the turn's token budget was exhausted.",
            "structured_output_retry_exhausted" => {
                "Claude could not produce the requested structured output."
            }
            SCHEMA_ENFORCEMENT_FAILED => {
                "Claude stopped: the response could not satisfy the required output schema."
            }
            "tool_deferred_unavailable" => {
                "Claude could not resume a deferred tool call: the tool is no longer available."
            }
            "turn_setup_failed" => "Claude could not start the turn.",
            "blocking_limit" | "prompt_too_long" => CONTEXT_FULL,
            "rapid_refill_breaker" => {
                "Claude stopped: the context refilled too quickly after compaction."
            }
            "image_error" => "Claude stopped: an image in the conversation could not be processed.",
            "model_error" => "Claude stopped: the model returned an error.",
            _ => return None,
        }
        .to_string(),
    )
}

/// v1 `claudeSignedOutMessage` (`provider/Drivers/ClaudeHome.ts:131-140`).
pub fn signed_out_message(cwd: &str, config_dir: Option<&str>) -> String {
    let configuration = match config_dir {
        Some(dir) => format!(
            " from {}, with CLAUDE_CONFIG_DIR set to {}",
            json!(cwd),
            json!(dir)
        ),
        None => String::new(),
    };
    format!(
        "Claude could not authenticate. For subscription login, run `claude auth login` on this environment's machine{configuration}, then start a new thread. For API-key authentication, check this instance's configured credentials."
    )
}

/// True when Claude refused this session's login or transcript because the machine is now signed
/// in to another account: the 2.1.x CLI's "OAuth 401: the login this session is using was
/// refused. The login saved on this machine was not used because it may be a different account",
/// "the host's token is for a different account than this machine's", and a resume refusal of a
/// transcript created by a different account.
pub(super) fn is_account_switch_refusal(text: &str) -> bool {
    // The CLI's own phrases only: a tool error that mentions another service's account must not
    // open a Claude sign-in request.
    const PHRASES: &[&str] = &[
        "allow-account-switch",
        "may be a different account",
        "token is for a different account than this machine",
        "created by a different account",
    ];
    let lower = text.to_ascii_lowercase();
    PHRASES.iter().any(|phrase| lower.contains(phrase))
}

/// The sign-in request and turn failure for [is_account_switch_refusal].
pub(super) fn account_switch_message() -> String {
    "This Claude session belongs to another Claude account than the one signed in now. Sign in again with that account (run `claude auth login` on this machine) to continue it, or start a new thread to continue with the current account.".to_owned()
}

/// A Claude `system/api_retry` message as GOAT's failure and attempt (v1
/// ClaudeResultFailure.ts:219 providerFailureFromApiRetry @ 916b5ccc1b2): HTTP 429 is a usage
/// limit, no status a connection failure, any other status the provider's error.
pub(super) fn api_retry(
    message: &Value,
) -> (
    goat2_contracts::ProviderFailure,
    goat2_contracts::ProviderRetry,
) {
    // The Anthropic API's error types (and the SDK's connection error): the error is provider
    // text, shown on the card and kept in the log, so an unknown one is not passed on.
    const KNOWN_ERRORS: &[&str] = &[
        "invalid_request_error",
        "authentication_error",
        "billing_error",
        "permission_error",
        "not_found_error",
        "request_too_large",
        "rate_limit_error",
        "api_error",
        "overloaded_error",
        "timeout_error",
        "connection_error",
        "unknown",
    ];
    let raw_error = &message["error"];
    let detail = raw_error.get("error").unwrap_or(raw_error);
    let error = detail
        .as_str()
        .or_else(|| detail.get("type").and_then(Value::as_str))
        .filter(|e| KNOWN_ERRORS.contains(e))
        .unwrap_or("unknown_error");
    let status = message.get("error_status").and_then(Value::as_u64);
    let billing = status != Some(429)
        && (status == Some(402)
            || error == "billing_error"
            || (error == "invalid_request_error"
                && detail
                    .get("message")
                    .and_then(Value::as_str)
                    .is_some_and(is_credit_balance_error)));
    let count = |key: &str| {
        message
            .get(key)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite())
            .map(|n| n.trunc().clamp(0.0, f64::from(u32::MAX)) as u64)
    };
    let failure = goat2_contracts::ProviderFailure {
        class: match (status, billing) {
            (Some(429), _) => goat2_contracts::ProviderFailureClass::UsageLimit,
            (None, false) => goat2_contracts::ProviderFailureClass::TransportError,
            _ => goat2_contracts::ProviderFailureClass::ProviderError,
        },
        message: if billing {
            BILLING_GUIDANCE.to_owned()
        } else {
            format!("Claude API {}.", error.replace('_', " "))
        },
        code: Some(match (status, billing) {
            (_, true) => "billing_error".to_owned(),
            (Some(status), false) => format!("api_error_{status}"),
            (None, false) => error.to_owned(),
        }),
        retryable: Some(!billing),
        reset_at: None,
        log: None,
    };
    let retry = goat2_contracts::ProviderRetry {
        attempt: count("attempt").unwrap_or(1).max(1) as u32,
        max_attempts: count("max_retries").map(|n| n.max(1) as u32),
        retry_delay_ms: count("retry_delay_ms"),
    };
    (failure, retry)
}
