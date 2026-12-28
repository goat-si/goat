//! Webhook filters of a routine: whether a delivery passes, and which filter held it back.
//!
//! The stored operators (equals, notEquals, startsWith, in, exists) are answered by the shared
//! evaluator, so they mean the same here and in schedule.test_filter. The text operators (contains,
//! notContains, containsIgnoreCase, regex) are answered here, by their stored name.

use goat2_contracts::text::{clamp_bytes, clamp_chars};
use goat2_host_ports::scheduled_tasks::webhook_template;
use goat2_host_ports::scheduled_tasks::{StoredWebhookFilter, StoredWebhookFilterOp};
use serde_json::Value;

use crate::gateway::store::PendingWebhook;

/// Longest text a text operator reads; the rest of a longer value is ignored.
const MAX_TEXT_BYTES: usize = 64 * 1024;
const MAX_PATTERN_BYTES: usize = 512;
/// Compiled size limit of a pattern. Matching is linear in the text either way.
const MAX_REGEX_BYTES: usize = 1024 * 1024;
const MAX_SHOWN_VALUE_CHARS: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextOp {
    Contains,
    NotContains,
    ContainsIgnoreCase,
    Regex,
}

impl TextOp {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "contains" => Some(Self::Contains),
            "notContains" => Some(Self::NotContains),
            "containsIgnoreCase" => Some(Self::ContainsIgnoreCase),
            "regex" => Some(Self::Regex),
            _ => None,
        }
    }
}

/// The name an operator is stored under.
fn op_name(op: StoredWebhookFilterOp) -> String {
    match serde_json::to_value(op) {
        Ok(Value::String(name)) => name,
        _ => format!("{op:?}"),
    }
}

/// Why the first filter that does not pass held delivery back; None when all pass. The text
/// names the configured filter and never quotes the request.
pub(crate) fn first_failure(
    filters: &[StoredWebhookFilter],
    delivery: &PendingWebhook,
) -> Option<String> {
    filters.iter().enumerate().find_map(|(index, filter)| {
        let name = op_name(filter.op);
        let verdict = match TextOp::from_name(&name) {
            Some(op) => matches_text(op, &filter.path, filter.value.as_ref(), delivery),
            None => Ok(
                webhook_template::failed_filter(std::slice::from_ref(filter), delivery).is_none(),
            ),
        };
        let problem = match verdict {
            Ok(true) => return None,
            Ok(false) => "did not match",
            Err(problem) => problem,
        };
        let shown = describe(&filter.path, &name, filter.value.as_ref());
        Some(format!("filter #{} ({shown}) {problem}", index + 1))
    })
}

fn describe(path: &str, op: &str, value: Option<&Value>) -> String {
    let quote = |value: &Value| {
        let text = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
        let text = goat2_secret_redaction::redact_text(&text);
        let cut = clamp_chars(&text, MAX_SHOWN_VALUE_CHARS);
        let more = if cut.len() < text.len() { "..." } else { "" };
        format!("'{cut}{more}'")
    };
    let path = clamp_chars(path, MAX_SHOWN_VALUE_CHARS);
    match value {
        Some(Value::Array(items)) => {
            let mut shown: Vec<String> = items.iter().take(5).map(quote).collect();
            if items.len() > shown.len() {
                shown.push(format!("{} more", items.len() - shown.len()));
            }
            format!("{path} {op} [{}]", shown.join(", "))
        }
        Some(value) if op != "exists" => format!("{path} {op} {}", quote(value)),
        _ => format!("{path} {op}"),
    }
}

/// Answers a text operator. As with the stored operators, a missing value never passes, a [] path
/// passes when any item does, and notContains passes only when no item contains the text.
fn matches_text(
    op: TextOp,
    path: &str,
    value: Option<&Value>,
    delivery: &PendingWebhook,
) -> Result<bool, &'static str> {
    let Some(wanted) = value.and_then(Value::as_str).filter(|v| !v.is_empty()) else {
        return Err("has no text to look for");
    };
    let regex = match op {
        TextOp::Regex => Some(compile(wanted)?),
        _ => None,
    };
    let wanted_lower = wanted.to_lowercase();
    let hit = |text: &String| {
        let text = clamp_bytes(text, MAX_TEXT_BYTES);
        match op {
            TextOp::Contains | TextOp::NotContains => text.contains(wanted),
            TextOp::ContainsIgnoreCase => text.to_lowercase().contains(&wanted_lower),
            TextOp::Regex => regex.as_ref().is_some_and(|re| re.is_match(&text)),
        }
    };
    let Some(texts) = texts_at(path, delivery) else {
        return Ok(false);
    };
    Ok(match op {
        TextOp::NotContains => !texts.iter().any(hit),
        _ => texts.iter().any(hit),
    })
}

fn compile(pattern: &str) -> Result<regex::Regex, &'static str> {
    if pattern.len() > MAX_PATTERN_BYTES {
        return Err("has a pattern that is too long");
    }
    regex::RegexBuilder::new(pattern)
        .size_limit(MAX_REGEX_BYTES)
        .dfa_size_limit(MAX_REGEX_BYTES)
        .build()
        .map_err(|_| "has an invalid pattern")
}

/// The text values at path: one, or the items of a [] path. None when nothing is there or it is
/// an object or a list.
fn texts_at(path: &str, delivery: &PendingWebhook) -> Option<Vec<String>> {
    let form = delivery.headers.get("content-type").is_some_and(|v| {
        v.to_ascii_lowercase()
            .contains("application/x-www-form-urlencoded")
    });
    if path == "body" {
        return Some(vec![String::from_utf8_lossy(&delivery.body).into_owned()]);
    }
    if let Some(tail) = path.strip_prefix("body.")
        && !form
    {
        let body: Value = serde_json::from_slice(&delivery.body).ok()?;
        let segments: Vec<&str> = tail.split('.').collect();
        let mut texts = Vec::new();
        let found = collect(&body, &segments, &mut texts);
        return (found && (path.contains("[]") || !texts.is_empty())).then_some(texts);
    }
    // Headers, query values and form fields are single texts; the shared template reads and redacts
    // them the way every other use of the path does.
    let (text, missing) = webhook_template::render_post(&format!("{{{{{path}}}}}"), delivery);
    missing.is_empty().then(|| vec![text])
}

/// Adds the scalars at segments to out. Returns whether the path exists.
fn collect(value: &Value, segments: &[&str], out: &mut Vec<String>) -> bool {
    let Some((segment, rest)) = segments.split_first() else {
        match value {
            Value::String(text) => out.push(text.clone()),
            Value::Number(_) | Value::Bool(_) => out.push(value.to_string()),
            _ => {}
        }
        return true;
    };
    let Some(name) = segment.strip_suffix("[]") else {
        return value.get(*segment).is_some_and(|v| collect(v, rest, out));
    };
    match value.get(name) {
        Some(Value::Null) => true,
        Some(Value::Array(items)) => {
            for item in items {
                collect(item, rest, out);
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delivery() -> PendingWebhook {
        PendingWebhook {
            delivery_id: "d".into(),
            webhook_id: "w".into(),
            body: br#"{"title":"Fix Login Bug","n":42,"obj":{"a":1},"labels":[{"name":"Bug"},{"name":"ui"}]}"#
                .to_vec(),
            headers: [
                ("content-type".to_owned(), "application/json".to_owned()),
                ("x-event".to_owned(), "pull_request.opened".to_owned()),
            ]
            .into(),
            path: "/v1/hooks/w".into(),
            query: "env=Production".into(),
            received_at_ms: 0,
        }
    }

    fn passes(op: &str, path: &str, value: &str) -> bool {
        let op = TextOp::from_name(op).unwrap();
        matches_text(op, path, Some(&value.into()), &delivery()).unwrap()
    }

    #[test]
    fn text_operators_read_body_header_query_and_list_values() {
        for (op, path, value, expected) in [
            ("contains", "body.title", "Login", true),
            ("contains", "body.title", "login", false),
            ("containsIgnoreCase", "body.title", "lOGIN", true),
            ("containsIgnoreCase", "query.env", "prod", true),
            ("contains", "headers.x-event", "request.", true),
            ("contains", "body.n", "4", true),
            ("contains", "body", "\"n\":42", true),
            ("contains", "body.missing", "x", false),
            ("contains", "body.obj", "a", false),
            ("contains", "body.labels[].name", "ui", true),
            ("notContains", "body.title", "Login", false),
            ("notContains", "body.title", "Crash", true),
            ("notContains", "body.missing", "x", false),
            ("notContains", "body.labels[].name", "Bug", false),
            ("notContains", "body.labels[].name", "docs", true),
            ("regex", "body.title", r"^Fix\s+\w+", true),
            ("regex", "body.title", r"^Login", false),
            ("regex", "headers.x-event", r"(opened|closed)$", true),
        ] {
            assert_eq!(passes(op, path, value), expected, "{path} {op} {value}");
        }
    }

    #[test]
    fn a_regex_is_bounded_and_an_unusable_one_says_so() {
        let check = |pattern: &str, delivery: &PendingWebhook| {
            matches_text(TextOp::Regex, "body", Some(&pattern.into()), delivery)
        };
        let mut long = delivery();
        long.body = "a".repeat(2 * MAX_TEXT_BYTES).into_bytes();
        // Exponential for a backtracking engine; this must simply answer.
        assert_eq!(check("^(a+)+$", &long), Ok(true));
        assert_eq!(check("^(a+)+b$", &long), Ok(false));
        assert_eq!(check("(", &long), Err("has an invalid pattern"));
        assert_eq!(
            check("(?:a{1000}){1000}", &long),
            Err("has an invalid pattern")
        );
        let too_long = "a".repeat(MAX_PATTERN_BYTES + 1);
        assert_eq!(
            check(&too_long, &long),
            Err("has a pattern that is too long")
        );
    }

    #[test]
    fn the_reason_names_the_first_failing_filter_and_hides_secrets() {
        let filter = |op, value: Option<Value>| StoredWebhookFilter {
            path: "body.title".into(),
            op,
            value,
        };
        let reason = |filters: &[StoredWebhookFilter]| first_failure(filters, &delivery());
        let exists = filter(StoredWebhookFilterOp::Exists, None);
        assert_eq!(reason(std::slice::from_ref(&exists)), None);
        let list = serde_json::json!(["a", "b"]);
        assert_eq!(
            reason(&[exists, filter(StoredWebhookFilterOp::In, Some(list))]).unwrap(),
            "filter #2 (body.title in ['a', 'b']) did not match"
        );
        let token = format!("ghp_{}", "a1B2".repeat(9));
        let secret = filter(StoredWebhookFilterOp::Equals, Some(token.clone().into()));
        let shown = reason(&[secret]).unwrap();
        assert!(!shown.contains(&token), "{shown}");
        assert!(!shown.contains("Login"), "{shown}");
    }
}
