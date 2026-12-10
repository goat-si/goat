//! Classification of Cursor failures without exposing provider output.
use crate::wire::ResultEvent;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureClass {
    Auth,
    UsageLimit,
    Transport,
    Provider,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub class: FailureClass,
    pub message: String,
    pub reset_at: Option<String>,
}

pub fn classify(
    result: Option<&ResultEvent>,
    error_record: Option<&str>,
    exit_code: Option<i32>,
    stderr_tail: &str,
) -> Option<Failure> {
    let failed = result.is_some_and(|r| r.is_error)
        || error_record.is_some()
        || (result.is_none() && exit_code != Some(0));
    if !failed {
        return None;
    }
    let evidence = [
        result.and_then(|r| r.error.as_deref()),
        result
            .filter(|r| r.is_error)
            .and_then(|r| r.result.as_deref()),
        error_record,
        Some(stderr_tail),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
    .to_ascii_lowercase();
    let class = if [
        "not logged in",
        "authentication",
        "unauthorized",
        "401",
        "invalid api key",
    ]
    .iter()
    .any(|s| evidence.contains(s))
    {
        FailureClass::Auth
    } else if [
        "usage limit",
        "rate limit",
        "quota",
        "429",
        "out of requests",
        "out of request",
    ]
    .iter()
    .any(|s| evidence.contains(s))
        || evidence.split("out of ").skip(1).any(|tail| {
            tail.split_whitespace().take(4).any(|word| {
                word.trim_matches(|c: char| !c.is_ascii_alphabetic())
                    .starts_with("request")
            })
        })
    {
        FailureClass::UsageLimit
    } else if result.is_some() || error_record.is_some() {
        FailureClass::Provider
    } else {
        FailureClass::Transport
    };
    let message = match class {
        FailureClass::Auth => "Cursor requires authentication.",
        FailureClass::UsageLimit => "Cursor usage limit reached.",
        FailureClass::Transport => "Cursor process failed.",
        FailureClass::Provider => "Cursor reported an error.",
    }
    .to_string();
    Some(Failure {
        class,
        message,
        reset_at: None,
    })
}

#[cfg(test)]
#[path = "failure_tests.rs"]
mod tests;
