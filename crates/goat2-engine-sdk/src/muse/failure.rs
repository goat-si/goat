//! Muse error text is classified, never surfaced. `failures.ts:1-68`.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FailureCategory {
    Auth,
    UsageLimit,
    Billing,
    ModelNotFound,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SafeFailure {
    pub message: String,
    pub kind: &'static str,
    pub auth: bool,
}

// JS ALONE matches at a word-independent punctuation/whitespace boundary.
fn alone(text: &str, phrase: &str) -> bool {
    text.match_indices(phrase).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = &text[i + phrase.len()..];
        let left = before.is_none_or(|c| c.is_whitespace() || ",;:!?(".contains(c));
        let right = after.is_empty()
            || after
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || ",;:!?)".contains(c))
            || after
                .strip_prefix('.')
                .is_some_and(|v| v.is_empty() || v.chars().next().is_some_and(char::is_whitespace));
        left && right
    })
}
fn any(text: &str, phrases: &[&str]) -> bool {
    phrases.iter().any(|p| alone(text, p))
}
fn combinations(text: &str, a: &[&str], b: &[&str]) -> bool {
    a.iter()
        .any(|x| b.iter().any(|y| alone(text, &format!("{x} {y}"))))
}
// The authentication alternative includes an optional six-character word suffix and spaces.
fn authentication_phrase(text: &str) -> bool {
    text.match_indices("authenticat").any(|(i, _)| {
        let tail = &text[i + "authenticat".len()..];
        let suffix_len = tail
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        if suffix_len > 6 {
            return false;
        }
        let mut rest = &tail[suffix_len..];
        if let Some(after) = rest.strip_prefix(':') {
            rest = after;
        }
        let spaces = rest.bytes().take_while(|b| *b == b' ').count();
        if spaces == 0 {
            return false;
        }
        rest = &rest[spaces..];
        ["required", "failed"].iter().any(|end| {
            rest.starts_with(end)
                && alone(
                    text,
                    &text[i..i
                        + "authenticat".len()
                        + suffix_len
                        + usize::from(tail[suffix_len..].starts_with(':'))
                        + spaces
                        + end.len()],
                )
        })
    })
}
/// `failureCategory` in `failures.ts:47-59`. `code` is accepted but unused by the TS source.
pub(crate) fn failure_category(
    status: Option<f64>,
    _code: Option<&str>,
    text: &str,
) -> Option<FailureCategory> {
    // JS slice(0, 2000) uses UTF-16 code units; cut before a split surrogate.
    let mut units = 0;
    let prefix: String = text
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= 2000
        })
        .collect();
    let t = prefix.to_lowercase();
    let auth = authentication_phrase(&t)
        || any(
            &t,
            &[
                "unauthorized",
                "unauthorised",
                "unauthenticated",
                "authentication required",
                "authentication failed",
                "authentication: required",
                "authentication: failed",
                "authenticate required",
                "authenticate failed",
                "not signed in",
                "not logged in",
                "sign in required",
                "sign-in required",
                "signin required",
                "log in required",
                "log-in required",
                "login required",
                "sign in again",
                "sign-in again",
                "signin again",
                "log in again",
                "log-in again",
                "login again",
                "invalid api key",
                "incorrect api key",
            ],
        )
        || combinations(
            &t,
            &["api key", "token", "credential", "credentials"],
            &[
                "expired",
                "has expired",
                "have expired",
                "been revoked",
                "has been revoked",
                "have been revoked",
            ],
        )
        || combinations(
            &t,
            &["expired"],
            &["api key", "token", "credential", "credentials"],
        );
    if status == Some(401.0) || status == Some(403.0) || auth {
        return Some(FailureCategory::Auth);
    }
    let billing = any(
        &t,
        &[
            "credit balance",
            "spend limit",
            "spending limit",
            "billing issue",
            "billing problem",
            "billing required",
            "billing error",
            "payment required",
            "payment failed",
            "payment method",
            "upgrade your plan",
            "upgrade to a plan",
        ],
    ) || combinations(
        &t,
        &[
            "no",
            "insufficient",
            "not enough",
            "out of",
            "no usage",
            "insufficient usage",
            "not enough usage",
            "out of usage",
        ],
        &["credit", "credits"],
    );
    if status == Some(402.0) || billing {
        return Some(FailureCategory::Billing);
    }
    let usage = any(
        &t,
        &[
            "plan limit",
            "out of usage",
            "out of requests",
            "rate limit",
            "rate limited",
            "rate limit exceeded",
            "rate limit reached",
            "usage limit for your account",
            "usage limit on your account",
            "usage limit for this account",
            "usage limit on this account",
            "usage limit for your team",
            "usage limit on your team",
            "usage limit for this team",
            "usage limit on this team",
            "usage limit for your plan",
            "usage limit on your plan",
            "usage limit for this plan",
            "usage limit on this plan",
        ],
    ) || combinations(
        &t,
        &[
            "usage quota",
            "request quota",
            "monthly quota",
            "team quota",
            "account quota",
            "plan quota",
        ],
        &["exceeded", "reached"],
    ) || combinations(
        &t,
        &["account", "team", "plan", "monthly", "daily"],
        &["usage limit"],
    );
    let claude = text.starts_with("You've hit your ")
        && text.split(['\n', '·']).next().is_some_and(|p| {
            p.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .any(|w| w == "limit")
        });
    if status == Some(429.0) || usage || claude {
        return Some(FailureCategory::UsageLimit);
    }
    let model = any(&t, &["unknown model", "no such model", "model not found"])
        || t.match_indices("model ").any(|(i, _)| {
            let tail = &t[i + 6..];
            [
                "not found",
                "does not exist",
                "is not available",
                "not supported",
            ]
            .iter()
            .any(|suffix| {
                if alone(&t, &format!("model {suffix}")) {
                    return true;
                }
                tail.split_once(' ').is_some_and(|(name, rest)| {
                    !name.is_empty()
                        && name.encode_utf16().count() <= 120
                        && !name.chars().any(char::is_whitespace)
                        && alone(&t, &format!("model {name} {suffix}"))
                        && rest.starts_with(suffix)
                })
            })
        });
    if model {
        Some(FailureCategory::ModelNotFound)
    } else {
        None
    }
}
/// Whether Muse's error object names a stop by the provider's content policy.
pub(crate) fn is_policy_refusal(error: &serde_json::Value) -> bool {
    ["code", "kind"]
        .into_iter()
        .filter_map(|key| error.get(key)?.as_str())
        .any(goat2_engine_api::is_policy_refusal)
}
/// Fixed safe sentences from `failures.ts:62-68`.
pub(crate) fn safe_failure(engine: &str, category: FailureCategory) -> SafeFailure {
    let (message, kind, auth) = match category {
        FailureCategory::Auth => (
            format!("{engine} sign-in required: the provider rejected the credentials."),
            "provider_error",
            true,
        ),
        FailureCategory::UsageLimit => (
            format!("{engine} usage limit reached."),
            "usage_limit",
            false,
        ),
        FailureCategory::Billing => (
            format!("{engine} stopped: the provider account needs billing or credits."),
            "provider_error",
            false,
        ),
        FailureCategory::ModelNotFound => (
            format!("{engine} stopped: the selected model was not found."),
            "provider_error",
            false,
        ),
    };
    SafeFailure {
        message,
        kind,
        auth,
    }
}
/// Muse's broader fallback matching from `engines/muse/index.ts:403-406`.
pub(crate) fn turn_category(error: &serde_json::Value, detail: &str) -> Option<FailureCategory> {
    if error.get("quota").is_some() {
        return Some(FailureCategory::UsageLimit);
    }
    if let Some(category) =
        failure_category(error["status"].as_f64(), error["code"].as_str(), detail)
    {
        return Some(category);
    }
    let lower = detail.to_lowercase();
    let one_between = |prefix: &str, suffix: &str| {
        lower.match_indices(prefix).any(|(i, _)| {
            let after = &lower[i + prefix.len()..];
            after.chars().next().is_some_and(|c| {
                !matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
                    && c.len_utf16() == 1
                    && after[c.len_utf8()..].starts_with(suffix)
            })
        })
    };
    if ["auth", "login", "unauthor"]
        .iter()
        .any(|s| lower.contains(s))
        || lower.contains("signin")
        || one_between("sign", "in")
    {
        Some(FailureCategory::Auth)
    } else if lower.contains("quota")
        || one_between("usage", "limit")
        || one_between("rate", "limit")
    {
        Some(FailureCategory::UsageLimit)
    } else {
        None
    }
}
