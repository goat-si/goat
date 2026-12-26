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

/// The failure category Pi's text clearly states, if any.
pub(super) fn category(text: &str) -> Option<Category> {
    let text: String = text.chars().take(2000).collect::<String>().to_lowercase();
    let any = |phrases: &[&str]| phrases.iter().any(|phrase| alone(&text, phrase));
    if any(AUTH) {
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

/// The typed code of a fixed sentence.
pub(super) fn code_of(message: &str) -> Option<&'static str> {
    NAMES
        .into_iter()
        .flat_map(|name| [(name, true), (name, false)])
        .any(|(name, partial)| message == goat2_engine_api::schema_failure_message(name, partial))
        .then_some(goat2_engine_api::SCHEMA_ENFORCEMENT_FAILED)
}

/// The failure class of a fixed sentence, and whether it asks the person to sign in.
pub(super) fn class_of(message: &str) -> (ProviderFailureClass, bool) {
    let words = NAMES
        .into_iter()
        .find_map(|name| message.strip_prefix(name)?.strip_prefix(' '));
    match words {
        Some(USAGE_TEXT) => (ProviderFailureClass::UsageLimit, false),
        Some(AUTH_TEXT) => (ProviderFailureClass::ProviderError, true),
        _ if code_of(message).is_some() => (ProviderFailureClass::ValidationError, false),
        _ => (ProviderFailureClass::ProviderError, false),
    }
}
