//! Fixed failure text for Pi. Pi's error text can quote anything (keys, paths, prompts), so it
//! is only classified here and never passed on. Categories and phrase rules follow the helper's
//! apps/engine-helper/src/failures.ts (v1 packages/provider-cursor/src/server/cloud/runError.ts:
//! a bounded prefix, phrases that stand alone, never inside a name or path).
use goat2_contracts::ProviderFailureClass;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Category {
    Auth,
    UsageLimit,
    Billing,
    ModelNotFound,
    /// The answer could not satisfy its output schema.
    SchemaEnforcement,
    /// The provider's content policy ended the answer.
    PolicyRefusal,
}

const AUTH: &[&str] = &[
    "unauthorized",
    "unauthorised",
    "unauthenticated",
    "authentication failed",
    "authentication required",
    "authentication_error",
    "not signed in",
    "not logged in",
    "sign in required",
    "sign-in required",
    "login required",
    "log in again",
    "sign in again",
    "invalid api key",
    "incorrect api key",
    "invalid x-api-key",
    "api key expired",
    "api key has expired",
    "token expired",
    "token has expired",
    "expired token",
    "expired api key",
    "credentials expired",
    "401",
    "403",
];
const BILLING: &[&str] = &[
    "insufficient credits",
    "insufficient credit",
    "not enough credits",
    "out of credits",
    "no credits",
    "credit balance",
    "insufficient_quota",
    "spending limit",
    "spend limit",
    "billing issue",
    "billing error",
    "billing required",
    "payment required",
    "payment failed",
    "402",
];
const USAGE: &[&str] = &[
    "rate limit",
    "rate limited",
    "rate_limit_error",
    "rate limit exceeded",
    "rate limit reached",
    "too many requests",
    "quota exceeded",
    "quota reached",
    "usage limit reached",
    "usage limit exceeded",
    "plan limit",
    "out of requests",
    "429",
];
const MODEL: &[&str] = &[
    "model not found",
    "model_not_found",
    "unknown model",
    "no such model",
];

fn before_ok(c: Option<char>) -> bool {
    c.is_none_or(|c| c.is_whitespace() || ",;:!?(".contains(c))
}

/// `phrase` occurs in `text` (both lowercase) between whitespace, the ends, or sentence
/// punctuation; a period counts only when it ends the sentence.
fn alone(text: &str, phrase: &str) -> bool {
    let mut from = 0;
    while let Some(found) = text[from..].find(phrase) {
        let start = from + found;
        let end = start + phrase.len();
        let before = text[..start].chars().next_back();
        let mut after = text[end..].chars();
        let after_ok = match after.next() {
            None => true,
            Some('.') => after.next().is_none_or(char::is_whitespace),
            Some(c) => c.is_whitespace() || ",;:!?)".contains(c),
        };
        if before_ok(before) && after_ok {
            return true;
        }
        from = start + phrase.len().max(1);
    }
    false
}

/// Whether `text` (lowercase) is what Pi writes for an answer the content policy stopped: the provider's
/// stop reason behind one of its fixed openings, or its sentence for a refusal without an explanation.
fn names_policy_refusal(text: &str) -> bool {
    let reason = ["provider finish_reason: ", "provider stopped with: "]
        .into_iter()
        .find_map(|opening| text.strip_prefix(opening))
        .or_else(|| text.split_once(" prompt blocked: ").map(|(_, rest)| rest));
    text == "the model refused to complete the request"
        || reason
            .and_then(|rest| rest.split_whitespace().next())
            .is_some_and(goat2_engine_api::is_policy_refusal)
}

/// Whether the content policy ended this assistant message. Pi hands on the provider's own stop
/// reason; its error text, which may be the provider's explanation, is the second source.
pub(super) fn is_policy_refusal(message: &serde_json::Value) -> bool {
    let field = |key: &str| message.get(key).and_then(serde_json::Value::as_str);
    let stop = field("stopReason");
    stop != Some("aborted")
        && (field("rawStopReason").is_some_and(goat2_engine_api::is_policy_refusal)
            || (stop == Some("error")
                && field("errorMessage").and_then(category) == Some(Category::PolicyRefusal)))
}

/// The failure category Pi's text clearly states, if any.
pub(super) fn category(text: &str) -> Option<Category> {
    let text: String = text.chars().take(2000).collect::<String>().to_lowercase();
    let any = |phrases: &[&str]| phrases.iter().any(|phrase| alone(&text, phrase));
    if names_policy_refusal(&text) {
        Some(Category::PolicyRefusal)
    } else if any(AUTH) {
        Some(Category::Auth)
    } else if any(BILLING) {
        Some(Category::Billing)
    } else if any(USAGE) || (text.starts_with("you've hit your") && text.contains("limit")) {
        Some(Category::UsageLimit)
    } else if goat2_engine_api::names_schema_enforcement_failure(&text) {
        Some(Category::SchemaEnforcement)
    } else if any(MODEL)
        || (alone(&text, "model") && (alone(&text, "does not exist") || alone(&text, "not found")))
    {
        Some(Category::ModelNotFound)
    } else {
        None
    }
}

const AUTH_TEXT: &str = "sign-in required: the provider rejected the credentials.";
const USAGE_TEXT: &str = "usage limit reached.";
const BILLING_TEXT: &str = "stopped: the provider account needs billing or credits.";
const MODEL_TEXT: &str = "stopped: the selected model was not found.";

/// The names a fixed sentence can start with (PiProfile::name).
const NAMES: [&str; 3] = ["Pi", "OmO", "mhc"];

/// A fixed sentence for an engine's error text: name, then its category's words or fallback.
pub(super) fn safe(name: &str, text: Option<&str>, fallback: &str) -> String {
    safe_answer(name, text, fallback, false)
}

/// [safe] for an answer that failed, progress when the turn already showed text or used a tool.
pub(super) fn safe_answer(
    name: &str,
    text: Option<&str>,
    fallback: &str,
    progress: bool,
) -> String {
    let words = match text.and_then(category) {
        Some(Category::Auth) => AUTH_TEXT,
        Some(Category::UsageLimit) => USAGE_TEXT,
        Some(Category::Billing) => BILLING_TEXT,
        Some(Category::ModelNotFound) => MODEL_TEXT,
        Some(Category::PolicyRefusal) => return goat2_engine_api::policy_refusal_message(name),
        Some(Category::SchemaEnforcement) => {
            return goat2_engine_api::schema_failure_message(name, progress);
        }
        None if text.is_some_and(crate::inline_image::too_large) => {
            return crate::inline_image::SizeError::Payload.to_string();
        }
        None => fallback,
    };
    format!("{name} {words}")
}

/// The typed code of a fixed sentence, and whether trying again can help.
pub(super) fn code_of(message: &str) -> Option<(&'static str, bool)> {
    use goat2_engine_api as api;
    NAMES.into_iter().find_map(|name| {
        if [true, false]
            .map(|partial| api::schema_failure_message(name, partial))
            .iter()
            .any(|m| m == message)
        {
            Some((api::SCHEMA_ENFORCEMENT_FAILED, true))
        } else if message == api::policy_refusal_message(name) {
            Some((api::POLICY_REFUSAL, false))
        } else if message == api::empty_thinking_failure(name).message {
            Some((api::EMPTY_THINKING_LOOP, true))
        } else if message == api::echo_loop_failure(name).message {
            Some((api::ECHO_LOOP_BROKEN, true))
        } else {
            None
        }
    })
}

/// The failure class of a fixed sentence, and whether it asks the person to sign in.
pub(super) fn class_of(message: &str) -> (ProviderFailureClass, bool) {
    let words = NAMES
        .into_iter()
        .find_map(|name| message.strip_prefix(name)?.strip_prefix(' '));
    match words {
        Some(USAGE_TEXT) => (ProviderFailureClass::UsageLimit, false),
        Some(AUTH_TEXT) => (ProviderFailureClass::ProviderError, true),
        _ if code_of(message)
            .is_some_and(|(code, _)| code == goat2_engine_api::SCHEMA_ENFORCEMENT_FAILED) =>
        {
            (ProviderFailureClass::ValidationError, false)
        }
        _ => (ProviderFailureClass::ProviderError, false),
    }
}
