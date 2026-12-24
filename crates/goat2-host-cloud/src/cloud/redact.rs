//! Redaction of everything a driver returns, before it is cached, stored, logged or answered.

use goat2_host_engines::providers::MIN_SECRET_CHARS;
use goat2_host_secrets::redact::{redact_text_with_sorted, redact_value_with_sorted, replacement};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

/// The stored provider secrets and those a driver read for its call, longest first.
pub(super) struct Redactor {
    secrets: Vec<String>,
}

impl Redactor {
    pub(super) fn new(stored: Vec<String>, kept: Vec<String>) -> Self {
        let mut secrets: Vec<String> = stored.into_iter().chain(kept).collect();
        secrets.retain(|secret| !secret.is_empty());
        secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
        secrets.dedup();
        Self { secrets }
    }

    /// Secrets long enough to be replaced inside a text. A shorter one would cut up normal words, so it is replaced only
    /// when it is the whole text.
    fn inside(&self) -> Vec<&str> {
        self.secrets
            .iter()
            .map(String::as_str)
            .filter(|secret| secret.chars().count() >= MIN_SECRET_CHARS)
            .collect()
    }

    pub(super) fn text(&self, text: &str) -> String {
        if self.secrets.iter().any(|secret| secret == text.trim()) {
            return replacement().to_owned();
        }
        redact_text_with_sorted(text, None, &self.inside())
    }

    /// None when the value no longer has its shape, so nothing unredacted is used instead.
    pub(super) fn value<T: Serialize + DeserializeOwned>(&self, value: &T) -> Option<T> {
        let mut json = serde_json::to_value(value).ok()?;
        redact_value_with_sorted(&mut json, None, &self.inside());
        self.whole(&mut json);
        serde_json::from_value(json).ok()
    }

    fn whole(&self, value: &mut Value) {
        match value {
            Value::String(text) if self.secrets.iter().any(|secret| secret == text) => {
                *text = replacement().to_owned();
            }
            Value::Array(items) => items.iter_mut().for_each(|item| self.whole(item)),
            Value::Object(map) => map.values_mut().for_each(|item| self.whole(item)),
            _ => {}
        }
    }
}
