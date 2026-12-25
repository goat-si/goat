//! The allowlist of attributes. A new one needs a line here, with the shape its values have.

use super::http::{METHODS, OTHER_METHOD, UNMATCHED_ROUTE};

/// An attribute value that passed the allowlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Value {
    Text(String),
    Number(i64),
}

enum Shape {
    Method,
    /// A route template of the host's own router (`/api/threads/{id}`), never a request's path.
    Route,
    HttpStatus,
}

const ALLOWED: &[(&str, Shape)] = &[
    (super::http::METHOD, Shape::Method),
    (super::http::ROUTE, Shape::Route),
    (super::http::STATUS, Shape::HttpStatus),
];

const MAX_ROUTE_CHARS: usize = 160;

/// `value` when `key` may leave the machine with it.
pub(super) fn allowed(key: &str, value: Value) -> Option<(&'static str, Value)> {
    let (key, shape) = ALLOWED.iter().find(|(name, _)| *name == key)?;
    let fits = match (shape, &value) {
        (Shape::Method, Value::Text(text)) => {
            METHODS.contains(&text.as_str()) || text == OTHER_METHOD
        }
        (Shape::Route, Value::Text(text)) => text == UNMATCHED_ROUTE || is_route_template(text),
        (Shape::HttpStatus, Value::Number(status)) => (100..=599).contains(status),
        _ => false,
    };
    fits.then_some((*key, value))
}

fn is_route_template(text: &str) -> bool {
    text.starts_with('/')
        && text.len() <= MAX_ROUTE_CHARS
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_-.{}*".contains(&b))
        && goat2_secret_redaction::redact_text(text) == text
}
