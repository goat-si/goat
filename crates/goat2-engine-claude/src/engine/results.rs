//! Turn outcomes and failure text from Claude result and api_retry messages, and the signed-out message.

use super::*;

const BILLING_GUIDANCE: &str = "Claude API billing blocked this request. Check your configured provider's balance and billing settings, then try again. If you connect directly to Anthropic, check your API credits in the Anthropic Console under Plans & Billing.";

pub(super) fn billing_guidance() -> &'static str {
    BILLING_GUIDANCE
}

const SCHEMA_ENFORCEMENT_FAILED: &str = "schema_enforcement_failed";

/// Whether a stop reason, if there is one, says that the content policy ended the answer.
pub(super) fn names_policy_refusal(stop_reason: Option<&Value>) -> bool {
    stop_reason
        .and_then(Value::as_str)
        .is_some_and(goat2_engine_api::is_policy_refusal)
}

impl Turn {
    /// The stop reason of the newest model message; a frame without one says nothing.
    pub(super) fn note_stop_reason(&mut self, stop_reason: Option<&Value>) {
        if stop_reason.is_some_and(Value::is_string) {
            self.refused = names_policy_refusal(stop_reason);
            self.resumption.note_stop_reason(stop_reason);
        }
    }

    /// Real model output resumed after an earlier retryable error/limit notice: clear sticky error
    /// latches so a later mid-stream usage limit still emits `AccountSignal` and `UsageLimited`
    /// for pool failover (mirroring host `waits.rs`), and a later failure is not misclassified.
    pub(super) fn clear_recovered_errors(&mut self) {
        self.usage_limit = false;
        self.usage_limit_emitted = false;
        self.usage_limit_reset_at = None;
        self.billing_failure = false;
        self.billing_spend_limit = false;
    }
}

pub(super) fn is_credit_balance_error(text: &str) -> bool {
    text.starts_with("Your credit balance is too low to access the Anthropic API.")
        || matches!(
            text,
            "Credit balance is too low" | "Credit balance is too low."
        )
}

fn value_has_enforced_spend_limit(value: &Value) -> bool {
    match value {
        Value::String(s) => goat2_engine_api::is_enforced_spend_limit(s),
        Value::Array(items) => items.iter().any(value_has_enforced_spend_limit),
        Value::Object(map) => map.values().any(value_has_enforced_spend_limit),
        _ => false,
    }
}

pub(super) fn has_enforced_spend_limit(message: &Value) -> bool {
    message
        .get("result")
        .is_some_and(value_has_enforced_spend_limit)
        || message
            .get("errors")
            .is_some_and(value_has_enforced_spend_limit)
        || message
            .get("error")
            .is_some_and(value_has_enforced_spend_limit)
}

pub(super) fn is_billing_failure(message: &Value, assistant_billing_error: bool) -> bool {
    if message.get("is_error").and_then(Value::as_bool) != Some(true) {
        return false;
    }
    if assistant_billing_error {
        return true;
    }
    let status = message.get("api_error_status").and_then(Value::as_u64);
    let result_text = message.get("result").and_then(Value::as_str).unwrap_or("");
    let is_api_error = status.is_some() || result_text.starts_with("API Error");
    if is_api_error && has_enforced_spend_limit(message) {
        return true;
    }
    match status {
        Some(402) => true,
        Some(400) | None => is_credit_balance_error(result_text),
        _ => false,
    }
}

pub(super) fn is_limit_signal(signal: &goat2_engine_api::AccountSignal) -> bool {
    use goat2_engine_api::AccountErrorCode as C;
    matches!(signal.code, Some(C::RateLimit | C::UsageLimit))
        || (signal.code.is_none() && signal.http_status == Some(429))
}

/// Inspects a `<synthetic>` assistant error frame for billing/spend-limit text.
pub(super) fn synthetic_has_billing_text(body: &Value) -> bool {
    body.get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .any(|text| {
            goat2_engine_api::is_enforced_spend_limit(text) || is_credit_balance_error(text)
        })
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
/// 5:20pm (Europe/Berlin)", "You're out of extra usage", "Credit balance is too low".
fn quota_notice(text: &str) -> Option<QuotaNotice> {
    let text = text.trim();
    if text.len() > MAX_QUOTA_NOTICE_BYTES || text.contains('\n') {
        return None;
    }
    if is_credit_balance_error(text) {
        return Some(QuotaNotice::Credits);
    }
    let text = text.replace('\u{2019}', "'");
    let rest = [
        "Usage limit reached",
        "Claude AI usage limit reached",
        "You're out of extra usage",
    ]
    .iter()
    .find_map(|notice| text.strip_prefix(notice))
    .or_else(|| {
        // Up to three words name the limit ("session", "weekly", "Opus weekly").
        let (name, rest) = text.strip_prefix("You've hit your ")?.split_once("limit")?;
        let words: Vec<_> = name.split_terminator(' ').collect();
        let named = (name.is_empty() || name.ends_with(' '))
            && words.len() <= 3
            && words.iter().all(|word| {
                !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            });
        named.then_some(rest)
    })?;
    let ends = matches!(rest, "" | ".") || rest.starts_with(" \u{b7} resets ");
    ends.then_some(QuotaNotice::Usage)
}

/// The latest text of a turn, all blocks of its message together, and who wrote it. A tool call
/// ends it: what follows the call is about something else.
#[derive(Debug)]
pub(super) struct LastText {
    message_id: Option<String>,
    /// Claude Code wrote it itself (model "<synthetic>").
    synthetic: bool,
    text: String,
}

impl LastText {
    /// Reads one root assistant message. The CLI may send the blocks of a message one by one.
    pub(super) fn observe(last: &mut Option<Self>, body: &Value) {
        let field = |key: &str| body.get(key).and_then(Value::as_str);
        let message_id = field("id").map(str::to_owned);
        let synthetic = field("model") == Some("<synthetic>");
        let blocks = body.get("content").and_then(Value::as_array);
        for block in blocks.into_iter().flatten() {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    let text = block.get("text").and_then(Value::as_str).unwrap_or("");
                    if text.trim().is_empty() {
                        continue;
                    }
                    match last {
                        Some(last) if message_id.is_some() && last.message_id == message_id => {
                            last.text.push_str(text);
                        }
                        _ => {
                            *last = Some(Self {
                                message_id: message_id.clone(),
                                synthetic,
                                text: text.to_owned(),
                            });
                        }
                    }
                }
                Some("tool_use" | "server_tool_use" | "mcp_tool_use") => *last = None,
                _ => {}
            }
        }
    }

    /// The model wrote `text`, or something that has it in it, however it was split into blocks.
    fn is_models_own(&self, text: &str) -> bool {
        let joined = |text: &str| text.split_whitespace().collect::<String>();
        !self.synthetic && joined(&self.text).contains(&joined(text))
    }
}

/// The quota stop Claude Code wrote as an ordinary answer, with the failed result it stands for.
/// Only text the model did not write counts, so a reply that quotes or repeats a notice stays an
/// answer. A result without text stands for Claude Code's own last message.
pub(super) fn quota_stop(turn: &Turn, message: &Value) -> Option<(QuotaNotice, Value)> {
    if !matches!(
        result_outcome(message, turn.interrupted, false, false),
        TurnOutcome::Done
    ) {
        return None;
    }
    let last = turn.last_text.as_ref();
    let result = message.get("result").and_then(Value::as_str);
    let text = match result.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) if last.is_some_and(|last| last.is_models_own(text)) => return None,
        Some(text) => text,
        None => last.filter(|last| last.synthetic)?.text.trim(),
    };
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
    let all_texts = compaction_taxonomy::collect_result_texts(message);
    if compaction_taxonomy::is_failed_auto_compaction_result(message) {
        return TurnOutcome::Failed {
            reason: compaction_taxonomy::AUTO_COMPACT_EXHAUSTED_MESSAGE.to_owned(),
        };
    }
    if (is_error || subtype != "success")
        && let Some(context_full) =
            compaction_taxonomy::classify_gateway_context_full(status, &all_texts)
    {
        return TurnOutcome::Failed {
            reason: context_full.message(),
        };
    }
    let accepted_models = if is_error || subtype != "success" {
        compaction_taxonomy::extract_accepted_models(&all_texts, Some(message))
    } else {
        Vec::new()
    };
    let accepted_guidance = compaction_taxonomy::format_accepted_models_guidance(&accepted_models);
    let with_accepted = |reason: String| match &accepted_guidance {
        Some(guidance) if !reason.to_ascii_lowercase().contains("accepted models:") => {
            format!("{reason} {guidance}")
        }
        _ => reason,
    };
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
            reason: with_accepted(
                listed
                    .or_else(|| terminal_error(terminal))
                    .unwrap_or_else(|| errors.join("\n"))
                    .if_empty(subtype),
            ),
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
        reason: with_accepted(
            listed
                .or(structured)
                .unwrap_or(result_text)
                .if_empty("Claude reported an error"),
        ),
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
            "compaction_failed" | "auto_compaction_failed" | "auto_compact_failed" => {
                compaction_taxonomy::AUTO_COMPACT_EXHAUSTED_MESSAGE
            }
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
    let retry_texts = compaction_taxonomy::collect_result_texts(message);
    let context_full = compaction_taxonomy::classify_gateway_context_full(status, &retry_texts);
    let accepted_models = compaction_taxonomy::extract_accepted_models(&retry_texts, Some(message));
    let accepted_guidance = compaction_taxonomy::format_accepted_models_guidance(&accepted_models);
    let enforced_spend_limit = value_has_enforced_spend_limit(raw_error);
    let billing = enforced_spend_limit
        || (status != Some(429)
            && (status == Some(402)
                || error == "billing_error"
                || (error == "invalid_request_error"
                    && detail
                        .get("message")
                        .and_then(Value::as_str)
                        .is_some_and(is_credit_balance_error))));
    // HTTP 400 responses carrying a future usage-limit reset timestamp promote to UsageLimit.
    let promoted_400_reset = (!billing && status == Some(400))
        .then(|| {
            let detail_msg = detail.get("message").and_then(Value::as_str).unwrap_or("");
            let signal = goat2_engine_api::AccountSignal::from_error(
                Some(400),
                &[detail_msg],
                Some(raw_error),
                util::now_ms(),
            )?;
            (signal.code == Some(goat2_engine_api::AccountErrorCode::RateLimit))
                .then(|| signal.reset_at_ms.map(util::rfc3339_ms))
                .flatten()
        })
        .flatten();
    let count = |key: &str| {
        message
            .get(key)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite())
            .map(|n| n.trunc().clamp(0.0, f64::from(u32::MAX)) as u64)
    };
    let is_rate_limited = !billing && (status == Some(429) || promoted_400_reset.is_some());
    let is_context_full = !billing && !is_rate_limited && context_full.is_some();
    let failure = goat2_contracts::ProviderFailure {
        class: match (status, billing, is_rate_limited) {
            (_, true, _) => goat2_contracts::ProviderFailureClass::ProviderError,
            (_, false, true) => goat2_contracts::ProviderFailureClass::UsageLimit,
            (None, false, false) => goat2_contracts::ProviderFailureClass::TransportError,
            _ => goat2_contracts::ProviderFailureClass::ProviderError,
        },
        message: if billing {
            BILLING_GUIDANCE.to_owned()
        } else if promoted_400_reset.is_some() {
            "Claude API rate limit reached. Try again later.".to_owned()
        } else if let Some(ref full) = context_full {
            full.message()
        } else if let Some(guidance) = accepted_guidance {
            format!("Claude API {}. {guidance}", error.replace('_', " "))
        } else {
            format!("Claude API {}.", error.replace('_', " "))
        },
        code: Some(match (status, billing, is_context_full) {
            (_, true, _) => "billing_error".to_owned(),
            (_, false, true) => "context_full".to_owned(),
            (Some(status), false, false) => format!("api_error_{status}"),
            (None, false, false) => error.to_owned(),
        }),
        retryable: Some(!billing && !is_context_full && accepted_models.is_empty()),
        reset_at: promoted_400_reset.map(Some),
        log: None,
    };
    let retry = goat2_contracts::ProviderRetry {
        attempt: count("attempt").unwrap_or(1).max(1) as u32,
        max_attempts: count("max_retries").map(|n| n.max(1) as u32),
        retry_delay_ms: count("retry_delay_ms"),
    };
    (failure, retry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforced_spend_limit_is_non_retryable_billing_even_on_429() {
        let (failure, _) = api_retry(&json!({
            "attempt": 1, "error_status": 429,
            "error": {"type": "rate_limit_error", "code": "enforced_spend_limit_reached"}
        }));
        assert_eq!(
            failure.class,
            goat2_contracts::ProviderFailureClass::ProviderError
        );
        assert_eq!(failure.code.as_deref(), Some("billing_error"));
        assert_eq!(failure.retryable, Some(false));
        assert_eq!(failure.reset_at, None);

        let (inner, mut rx) = tool_redaction_tests::test_inner_with_events("fixture", &[]);
        let mut state = inner.state.lock().unwrap();
        state.turn = Some(Turn::new("turn-spend".into(), None, None, None));
        inner.on_message(
            &mut state,
            &json!({
                "type": "system", "subtype": "api_retry", "attempt": 1, "error_status": 429,
                "error": {"type": "rate_limit_error", "message": "enforced_spend_limit_reached"}
            }),
        );
        inner.on_message(
            &mut state,
            &json!({
                "type": "result", "subtype": "success", "is_error": true,
                "api_error_status": 429, "result": "API Error: 429 enforced_spend_limit_reached"
            }),
        );
        let events = tool_redaction_tests::drain_events(&mut rx);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, EngineEvent::UsageLimited { .. }))
        );
        assert!(events.iter().any(|e| matches!(
            e, EngineEvent::AccountSignal { signal } if signal.code == Some(goat2_engine_api::AccountErrorCode::SpendLimit)
        )));
        assert!(events.iter().any(|e| matches!(
            e, EngineEvent::TurnFinished { outcome: TurnOutcome::Failed { reason }, .. } if reason.contains("billing")
        )));
        // A non-API error that merely quotes `enforced_spend_limit_reached` must not block the account.
        let non_api = json!({"type": "result", "subtype": "success", "is_error": true, "result": "log mentioned enforced_spend_limit_reached"});
        assert!(!is_billing_failure(&non_api, false));
        assert_eq!(
            account_signal(&non_api, false, false, 1_900_000_000_000),
            None
        );
    }

    #[test]
    fn http_400_with_reset_timestamp_promotes_to_rate_limit_and_usage_limited() {
        let future_ms = util::now_ms() + 3_600_000;
        let future_rfc = util::rfc3339_ms(future_ms);
        let (failure, _) = api_retry(&json!({
            "attempt": 1, "error_status": 400,
            "error": {"type": "invalid_request_error", "message": format!("Usage limit reached; resets at {future_rfc}")}
        }));
        assert_eq!(
            failure.class,
            goat2_contracts::ProviderFailureClass::UsageLimit
        );
        assert_eq!(failure.reset_at, Some(Some(future_rfc.clone())));

        let (inner, mut rx) = tool_redaction_tests::test_inner_with_events("fixture", &[]);
        let mut state = inner.state.lock().unwrap();
        state.turn = Some(Turn::new("turn-400".into(), None, None, None));
        inner.on_message(
            &mut state,
            &json!({
                "type": "result", "subtype": "success", "is_error": true, "api_error_status": 400,
                "result": format!("API Error: 400 Usage limit reached; resets at {future_rfc}")
            }),
        );
        let events = tool_redaction_tests::drain_events(&mut rx);
        assert!(events.iter().any(|e| matches!(
            e, EngineEvent::AccountSignal { signal }
                if signal.code == Some(goat2_engine_api::AccountErrorCode::RateLimit) && signal.reset_at_ms == Some(future_ms)
        )));
        assert!(events.iter().any(|e| matches!(
            e, EngineEvent::UsageLimited { reset_at, .. } if reset_at.as_deref() == Some(future_rfc.as_str())
        )));
    }
}
