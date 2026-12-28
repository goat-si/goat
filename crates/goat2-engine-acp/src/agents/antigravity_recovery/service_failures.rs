//! Failures of the service behind Antigravity that say nothing about the account's quota: a model the
//! organization, license or billing region does not allow, a model without free capacity, and a TLS
//! certificate this machine does not trust. Google sends the first two with the same HTTP status as a
//! used-up quota or a refused sign-in, so they are read by their reason and their words.

use super::{
    AntigravityMidTurnFailure, AntigravityRecoveryPlan, MAX_SCAN_BYTES, answer, bounded_slice,
    history, is_credits_depleted, quotes_a_tool, truncate_chars,
};
use crate::agents::antigravity_auth;
use crate::flavor::PromptError;
use crate::stderr::sanitize_error_text;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Tls,
    Capacity,
    ModelUnavailable,
}

/// Reasons and error codes, matched whole against the error's own code fields ([Own]).
const CODES: &[(Class, &str)] = &[
    (Class::Tls, "certificate_verify_failed"),
    (Class::Tls, "cert_has_expired"),
    (Class::Tls, "depth_zero_self_signed_cert"),
    (Class::Tls, "self_signed_cert_in_chain"),
    (Class::Tls, "unable_to_get_issuer_cert_locally"),
    (Class::Tls, "unable_to_verify_leaf_signature"),
    (Class::Tls, "err_tls_cert_altname_invalid"),
    (Class::Capacity, "model_capacity_exhausted"),
    (Class::ModelUnavailable, "unsupported_location"),
    (Class::ModelUnavailable, "license_required"),
];

/// Words of the error itself. Every phrase of one row has to be there.
const PHRASES: &[(Class, &[&str])] = &[
    (Class::Tls, &["certificate verify failed"]),
    (Class::Tls, &["failed to verify certificate"]),
    (Class::Tls, &["certificate signed by unknown authority"]),
    (Class::Tls, &["x509: certificate"]),
    (Class::Tls, &["invalid peer certificate"]),
    (Class::Tls, &["self-signed certificate"]),
    (Class::Tls, &["self signed certificate"]),
    (Class::Tls, &["unable to verify the first certificate"]),
    (Class::Tls, &["unable to get local issuer certificate"]),
    (Class::Tls, &["tls", "certificate has expired"]),
    (Class::Capacity, &["model_capacity_exhausted"]),
    (Class::Capacity, &["no capacity available"]),
    (Class::Capacity, &["model is overloaded"]),
    (Class::Capacity, &["overloaded", "unavailable"]),
    (Class::Capacity, &["experiencing high demand"]),
    (
        Class::ModelUnavailable,
        &["constraints/vertexai.allowedmodels"],
    ),
    (Class::ModelUnavailable, &["organization policy", "model"]),
    (Class::ModelUnavailable, &["disabled by your organization"]),
    (Class::ModelUnavailable, &["disabled by your administrator"]),
    (Class::ModelUnavailable, &["license is not assigned"]),
    (Class::ModelUnavailable, &["not have a valid license"]),
    (Class::ModelUnavailable, &["without a valid license"]),
    (Class::ModelUnavailable, &["license does not include"]),
    (Class::ModelUnavailable, &["user location is not supported"]),
    (Class::ModelUnavailable, &["not available in your country"]),
    (Class::ModelUnavailable, &["not available in your region"]),
    (Class::ModelUnavailable, &["not supported in your country"]),
    (Class::ModelUnavailable, &["not supported in your region"]),
    (Class::ModelUnavailable, &["billing region", "not"]),
];

/// Whether the error names the account's own quota, limit or credits, which then ended the turn whatever
/// else it says. RESOURCE_EXHAUSTED and HTTP 429 alone do not: Google sends them for a full model too.
/// "Exhausted your capacity" is its wording for a used-up quota.
fn states_account_quota(lower: &str) -> bool {
    const MARKERS: &[&str] = &[
        "quota_exhausted",
        "quota_exceeded",
        "quota exhausted",
        "quota exceeded",
        "quota reached",
        "quota will reset",
        "quotaresettimestamp",
        "quota_reset_timestamp",
        "model quota",
        "usage limit",
        "usage_limit",
        "usagelimit",
        "rate limit",
        "rate_limit",
        "ratelimit",
        "exhausted your capacity",
    ];
    MARKERS
        .iter()
        .chain(answer::LIMITS)
        .any(|marker| lower.contains(marker))
        || is_credits_depleted(lower)
}

/// `own`: the words of the error itself, lowercase. A tool's or an MCP server's failure in them is not
/// the model service's.
fn class_of_words(own: &str) -> Option<Class> {
    if quotes_a_tool(own) {
        return None;
    }
    PHRASES
        .iter()
        .find(|(_, phrases)| phrases.iter().all(|phrase| own.contains(phrase)))
        .map(|(class, _)| *class)
}

/// What the error says itself: the messages and codes of the error, its causes and its details, with the
/// violated quotas Google lists. Other strings of its data can repeat a request or a tool's output, and count
/// for nothing here.
struct Own<'a> {
    words: String,
    codes: Vec<&'a str>,
}

impl<'a> Own<'a> {
    fn of(error: &'a PromptError) -> Self {
        let mut words: Vec<&str> = history::error_texts(error)
            .map(|text| bounded_slice(text, MAX_SCAN_BYTES))
            .collect();
        let mut codes = Vec::new();
        let data = error.data.as_ref();
        for path in ["", "/error", "/cause", "/error/cause"] {
            let Some(object) = data.and_then(|data| data.pointer(path)) else {
                continue;
            };
            let items = |object: &'a Value, name: &str| {
                let list = object.get(name).and_then(Value::as_array);
                list.into_iter().flatten()
            };
            for object in std::iter::once(object).chain(items(object, "details")) {
                let named = [object.get("reason"), object.get("code")];
                codes.extend(named.into_iter().filter_map(|code| code?.as_str()));
                let violated = items(object, "violations").map(|quota| quota.get("description"));
                words.extend(
                    [Some(object), object.get("message")]
                        .into_iter()
                        .chain(violated)
                        .filter_map(|text| text?.as_str())
                        .map(|text| bounded_slice(text, MAX_SCAN_BYTES)),
                );
            }
        }
        Self {
            words: words.join("\n"),
            codes,
        }
    }
}

fn class_of(own: &Own<'_>) -> Option<Class> {
    let words = own.words.to_ascii_lowercase();
    let codes = own.codes.join("\n").to_ascii_lowercase();
    if states_account_quota(&words) || states_account_quota(&codes) {
        return None;
    }
    CODES
        .iter()
        .find(|(_, code)| own.codes.iter().any(|own| own.eq_ignore_ascii_case(code)))
        .map(|(class, _)| *class)
        .or_else(|| class_of_words(&words))
}

fn user_message(class: Class, detail: &str) -> String {
    let detail = match detail.trim() {
        "" => String::new(),
        detail => format!(" ({})", truncate_chars(detail, 240)),
    };
    match class {
        Class::Tls => format!(
            "Antigravity could not verify the server's TLS certificate{detail}. Sending again will not help until this is fixed: check the system clock, a proxy or antivirus that inspects HTTPS, and the certificates this machine trusts."
        ),
        Class::Capacity => "This model is out of capacity at Google right now. Your quota is not used up. Try again in a moment or switch models."
            .to_owned(),
        Class::ModelUnavailable => format!(
            "Google refused this model for your organization, license or billing region{detail}. Sending again will not help: switch models, or ask your administrator for access."
        ),
    }
}

pub(super) fn classify(
    error: &PromptError,
    extra_secrets: &[String],
) -> Option<AntigravityRecoveryPlan> {
    let class = class_of(&Own::of(error))?;
    let message = sanitize_error_text(bounded_slice(&error.message, MAX_SCAN_BYTES), extra_secrets);
    let user_message = user_message(class, &message);
    Some(AntigravityRecoveryPlan {
        failure: match class {
            Class::Tls => AntigravityMidTurnFailure::TlsVerificationFailed { message },
            Class::Capacity => AntigravityMidTurnFailure::ModelCapacityExhausted { message },
            Class::ModelUnavailable => AntigravityMidTurnFailure::ModelUnavailable { message },
        },
        // Nothing is sent again. A process reads the trusted certificates once, so only a new one sees
        // the person's fix.
        restart_process: class == Class::Tls,
        retire_session: false,
        user_message: Some(user_message),
        usage_limit_reset_at: None,
    })
}

/// When the error is one of these: what it says itself, words and codes, which is all that can still say
/// something about the account. A required sign-in is none of these.
pub(crate) fn own_text(error: &PromptError) -> Option<String> {
    if antigravity_auth::is_sign_in_required(error.code, &error.message) {
        return None;
    }
    let own = Own::of(error);
    class_of(&own)?;
    Some(format!("{}\n{}", own.words, own.codes.join("\n")))
}

fn class_of_text(text: &str) -> Option<Class> {
    let lower = bounded_slice(text, MAX_SCAN_BYTES).to_ascii_lowercase();
    if states_account_quota(&lower) {
        return None;
    }
    class_of_words(&lower)
}

/// What to tell the person when a log line that ends the process names one of these.
pub(crate) fn fatal_line_message(line: &str, extra_secrets: &[String]) -> Option<String> {
    let safe = sanitize_error_text(bounded_slice(line, MAX_SCAN_BYTES), extra_secrets);
    class_of_text(&safe).map(|class| user_message(class, &safe))
}

/// The same for a notice that is in the thread already, so its text is not repeated.
pub(super) fn notice_message(notice: &str) -> Option<String> {
    class_of_text(notice).map(|class| user_message(class, ""))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::classify_prompt_error;
    use super::*;

    fn plan(message: &str, data: Option<Value>) -> Option<AntigravityRecoveryPlan> {
        classify_prompt_error(&PromptError {
            code: -32603,
            message: message.into(),
            data,
        })
    }

    #[test]
    fn each_failure_of_the_service_has_its_own_class() {
        use AntigravityMidTurnFailure as F;
        for message in [
            "User location is not supported for the API use.",
            "403 PERMISSION_DENIED: Organization policy blocks this model",
            "You do not have a valid license for Gemini",
            "RESOURCE_EXHAUSTED: this billing region is not supported",
        ] {
            let plan = plan(message, None).expect(message);
            assert!(
                matches!(plan.failure, F::ModelUnavailable { .. }),
                "{plan:?}"
            );
            assert!(!plan.restart_process && !plan.retire_session, "{message}");
        }
        for (message, data) in [
            ("The model is overloaded. Please try again later.", None),
            (
                "agent executor error: Error 503, Message: Overloaded., Status: UNAVAILABLE",
                None,
            ),
            (
                "Internal error",
                Some(json!({"error": {"details": [{"reason": "MODEL_CAPACITY_EXHAUSTED"}]}})),
            ),
        ] {
            let plan = plan(message, data).expect(message);
            assert!(
                matches!(plan.failure, F::ModelCapacityExhausted { .. }),
                "{plan:?}"
            );
            assert!(!plan.restart_process && !plan.retire_session, "{message}");
        }
        for (message, data) in [
            (
                "[SSL: CERTIFICATE_VERIFY_FAILED] certificate verify failed",
                None,
            ),
            ("invalid peer certificate: UnknownIssuer", None),
            (
                "fetch failed",
                Some(json!({"cause": {"code": "SELF_SIGNED_CERT_IN_CHAIN"}})),
            ),
            (
                "fetch failed",
                Some(json!({"error": {"cause": {"code": "CERT_HAS_EXPIRED"}}})),
            ),
        ] {
            let plan = plan(message, data).expect(message);
            assert!(
                matches!(plan.failure, F::TlsVerificationFailed { .. }),
                "{plan:?}"
            );
            assert!(!plan.retire_session, "{message}");
        }
    }

    #[test]
    fn the_accounts_own_quota_wins_and_quoted_text_does_not_count() {
        for (message, data) in [
            ("Individual quota reached. The model is overloaded.", None),
            (
                "You have exhausted your capacity on this model. Your quota will reset after 2h. RESOURCE_EXHAUSTED",
                None,
            ),
            ("Out of AI credits: no capacity available", None),
            (
                "RESOURCE_EXHAUSTED: quota exceeded; model is overloaded",
                None,
            ),
            ("Quota exhausted. No capacity available", None),
            (
                "RESOURCE_EXHAUSTED",
                Some(json!({"request": {"text": "MODEL_CAPACITY_EXHAUSTED"}})),
            ),
            // A request the error repeats is not the error's own words.
            (
                "RESOURCE_EXHAUSTED",
                Some(json!({"request": {"text": "why is the model is overloaded message shown?"}})),
            ),
        ] {
            let plan = plan(message, data).expect(message);
            assert!(
                matches!(
                    plan.failure,
                    AntigravityMidTurnFailure::QuotaExhausted { .. }
                ),
                "{plan:?}"
            );
        }
        for message in [
            "MCP server drive failed: certificate verify failed",
            "tool web_fetch failed: 503 overloaded, unavailable",
            "Internal error",
        ] {
            assert_eq!(plan(message, None), None, "{message}");
        }
    }

    /// Every wording the host reads as the account's limit keeps its signal beside a full model.
    #[test]
    fn a_stated_limit_of_the_account_always_reaches_the_host() {
        for limit in [
            "usage limit exceeded",
            "usage_limit_reached",
            "UsageLimitExceeded",
            "RATE_LIMIT_EXCEEDED",
            "rateLimitExceeded",
            "rate limit reached",
            "model quota used",
        ] {
            let error = PromptError {
                code: -32603,
                message: format!("{limit}; model is overloaded"),
                data: None,
            };
            assert_eq!(own_text(&error), None, "{limit}");
        }
    }

    /// What the error repeats of a request decides nothing, in either direction. Google's own list of
    /// violated quotas does.
    #[test]
    fn only_the_errors_own_fields_name_the_accounts_quota() {
        let capacity = |extra: Value| {
            let mut data = json!({"error": {"details": [{"reason": "MODEL_CAPACITY_EXHAUSTED"}]}});
            data["request"] = extra;
            plan("RESOURCE_EXHAUSTED", Some(data)).map(|plan| plan.failure)
        };
        for text in [
            "why did I hit my usage limit?",
            "rate limit",
            "quota exceeded",
        ] {
            assert!(
                matches!(
                    capacity(json!({"text": text, "reason": "QUOTA_EXHAUSTED"})),
                    Some(AntigravityMidTurnFailure::ModelCapacityExhausted { .. })
                ),
                "{text}"
            );
        }
        let violated = json!({"error": {"details": [
            {"violations": [{"description": "Quota exceeded for requests per day"}]}
        ]}});
        let plan = plan(
            "RESOURCE_EXHAUSTED: the model is overloaded",
            Some(violated),
        );
        assert!(
            matches!(
                plan.as_ref().map(|plan| &plan.failure),
                Some(AntigravityMidTurnFailure::QuotaExhausted { .. })
            ),
            "{plan:?}"
        );
    }

    #[test]
    fn a_line_that_ends_the_process_names_the_cause() {
        use crate::flavor::{AcpFlavor, StderrLine};
        let line = |line: &str| {
            crate::agents::antigravity::Antigravity::default().stderr_line_with_secrets(line, &[])
        };
        for text in [
            "E1213 10:00:00.000000 1234 local_connection.py:88] harness stderr: Agent run failed: x509: certificate has expired",
            "ERROR: transport is closing: tls: failed to verify certificate",
        ] {
            assert!(
                matches!(line(text), StderrLine::Fail(message) if message.contains("TLS certificate")),
                "{text}"
            );
        }
        // Without the end of the connection the agent goes on by itself.
        assert_eq!(
            line("ERROR: telemetry upload: x509: certificate has expired"),
            StderrLine::Ignore
        );
    }

    /// A quota notice that agy writes as its answer is one only when the quota is the account's.
    #[test]
    fn a_full_model_in_the_answer_is_no_usage_limit() {
        let notice = |message: &str| {
            answer::usage_limit(&format!(
                "\n\u{26a0} agent executor error: generating and executing: Error 429, Message: {message}, Status: RESOURCE_EXHAUSTED, Details: []\n"
            ))
        };
        assert_eq!(notice("No capacity available for model x."), None);
        assert!(notice("Individual quota reached.").is_some());
    }
}
