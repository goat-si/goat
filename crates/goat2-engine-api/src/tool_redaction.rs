//! Unified tool-call argument, metadata, and output redaction policy shared across engine drivers
//! (Codex, ACP, Claude).
//!
//! Combines per-session exact-match secrets (the GOAT MCP bearer token, the instance's private
//! home directory, and redactable external MCP server secrets) with the single shared credential
//! ruleset (`goat2-secret-redaction` over `packages/secret-redaction/rules.json`).

use std::path::Path;

use goat2_contracts::{COMPACT_TOOL_OUTPUT_MAX_BYTES, CompactToolOutput, TurnItemBody};
use serde_json::{Map, Value};

/// Replacement marker for session-owned credentials (GOAT MCP bearer token, external MCP secrets).
pub const REDACTED_CREDENTIAL: &str = "[redacted]";
/// Replacement marker for a provider instance's private home directory.
pub const REDACTED_HOME: &str = "<instance home>";

/// Exact-match session secret redactor paired with the shared `goat2-secret-redaction` ruleset.
#[derive(Debug, Clone, Default)]
pub struct ToolRedaction {
    /// `(secret, replacement)`, sorted longest-first and deduplicated by needle.
    needles: Vec<(String, &'static str)>,
}

impl ToolRedaction {
    /// Builds a redactor from the session's GOAT MCP `bearer_token` and optional private `home`
    /// directory (replaced both as given and canonicalized).
    pub fn new(bearer_token: &str, home: Option<&Path>) -> Self {
        let mut home_paths = Vec::new();
        if let Some(home) = home {
            let canonical = std::fs::canonicalize(home).ok();
            for path in [Some(home.to_path_buf()), canonical].into_iter().flatten() {
                let path = path.to_string_lossy().trim_end_matches('/').to_owned();
                if !path.is_empty() {
                    home_paths.push(path);
                }
            }
        }
        Self::from_paths(bearer_token, &home_paths)
    }

    /// Builds a redactor from `bearer_token` and already-resolved `home_paths`.
    pub fn from_paths(bearer_token: &str, home_paths: &[String]) -> Self {
        let mut needles: Vec<(String, &'static str)> = Vec::new();
        if !bearer_token.is_empty() {
            needles.push((bearer_token.to_owned(), REDACTED_CREDENTIAL));
        }
        for path in home_paths.iter().filter(|p| !p.is_empty()) {
            needles.push((path.clone(), REDACTED_HOME));
        }
        Self::sort_and_dedup(&mut needles);
        Self { needles }
    }

    /// Adds additional exact-match secret needles (e.g. redactable external MCP server secrets),
    /// maintaining longest-first order and deduplication.
    pub fn with_extra_secrets<'a>(mut self, secrets: impl IntoIterator<Item = &'a str>) -> Self {
        for secret in secrets {
            if !secret.is_empty() {
                self.needles.push((secret.to_owned(), REDACTED_CREDENTIAL));
            }
        }
        Self::sort_and_dedup(&mut self.needles);
        self
    }

    fn sort_and_dedup(needles: &mut Vec<(String, &'static str)>) {
        needles.sort_by(|(a, _), (b, _)| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        needles.dedup_by(|a, b| a.0 == b.0);
    }

    /// The sorted, deduplicated `(needle, replacement)` pairs (for chunk-aware stream scrubbers).
    pub fn needles(&self) -> &[(String, &'static str)] {
        &self.needles
    }

    /// Replaces the session's own exact-match secrets (bearer token, instance home, extra secrets)
    /// in a single longest-first pass so replacement text is never re-scanned.
    pub fn replace_all(&self, text: &str) -> String {
        goat2_secret_redaction::redact_exact_pairs_sorted(text, &self.needles)
    }

    /// Replaces the session's own exact-match secrets in every string and object key of `value`,
    /// keeping colliding redacted keys apart.
    pub fn value_in_place(&self, value: &mut Value) {
        if self.needles.is_empty() {
            return;
        }
        match value {
            Value::String(s) if self.needles.iter().any(|(n, _)| s.contains(n.as_str())) => {
                *s = self.replace_all(s);
            }
            Value::Array(items) => items.iter_mut().for_each(|v| self.value_in_place(v)),
            Value::Object(map) => {
                for (key, mut v) in std::mem::take(map) {
                    self.value_in_place(&mut v);
                    goat2_secret_redaction::insert_apart(map, self.replace_all(&key), v);
                }
            }
            _ => {}
        }
    }

    /// Applies both session-exact needles and the shared `goat2-secret-redaction` JSON credential
    /// ruleset to `value`; returns `true` if anything changed.
    pub fn scrub_value(&self, value: &mut Value) -> bool {
        let before = value.clone();
        self.value_in_place(value);
        goat2_secret_redaction::redact_json_credentials(value);
        *value != before
    }

    /// Scrubs a `goat_call` target object key-by-key: if `"path"` changes under session or shared
    /// credential rules, drops the whole target (`Value::Null`); any other changed key is removed
    /// alone so `path` and unrelated safe keys survive. A non-object non-null input that changes
    /// is dropped (`Value::Null`).
    pub fn scrub_target(&self, input: &mut Value) {
        let Value::Object(map) = input else {
            if !input.is_null() && self.scrub_value(input) {
                *input = Value::Null;
            }
            return;
        };
        let mut changed = Vec::new();
        for (key, value) in map.iter() {
            let mut alone = Value::Object(Map::from_iter([(key.clone(), value.clone())]));
            if self.scrub_value(&mut alone) {
                changed.push(key.clone());
            }
        }
        if changed.iter().any(|key| key == "path") {
            *input = Value::Null;
            return;
        }
        for key in changed {
            map.remove(&key);
        }
    }

    /// Scrubs compact tool output metadata in place, keeping it only while it still parses as
    /// [CompactToolOutput] within [COMPACT_TOOL_OUTPUT_MAX_BYTES].
    pub fn scrub_output_meta(&self, output_meta: &mut Option<Box<CompactToolOutput>>) {
        let Some(meta) = output_meta.as_deref() else {
            return;
        };
        let mut value = serde_json::to_value(meta).unwrap_or(Value::Null);
        if !self.scrub_value(&mut value) {
            return;
        }
        *output_meta = serde_json::from_value::<CompactToolOutput>(value)
            .ok()
            .filter(|meta| {
                goat2_contracts::compact_tool_output_bytes(meta) <= COMPACT_TOOL_OUTPUT_MAX_BYTES
            })
            .map(Box::new);
    }

    /// Validates a compact tool output JSON value against session and shared credential rules,
    /// dropping it whole (`None`) if any secret rule modifies it.
    pub fn scrub_output_meta_drop_if_changed(
        &self,
        mut compact: Value,
    ) -> Option<Box<CompactToolOutput>> {
        if self.scrub_value(&mut compact) {
            return None;
        }
        serde_json::from_value::<CompactToolOutput>(compact)
            .ok()
            .filter(|meta| {
                goat2_contracts::compact_tool_output_bytes(meta) <= COMPACT_TOOL_OUTPUT_MAX_BYTES
            })
            .map(Box::new)
    }

    /// Scrubs an MCP `DynamicTool` body's target (`input`) and compact metadata (`output_meta`).
    pub fn scrub_mcp_body(&self, body: &mut TurnItemBody) {
        let TurnItemBody::DynamicTool {
            input, output_meta, ..
        } = body
        else {
            return;
        };
        self.scrub_target(input);
        self.scrub_output_meta(output_meta);
    }

    /// Scrubs tool output text through session needles and the shared `goat2-secret-redaction`
    /// text rules.
    pub fn scrub_output_text(&self, text: &str) -> String {
        let text = if self.needles.iter().any(|(n, _)| text.contains(n.as_str())) {
            self.replace_all(text)
        } else {
            text.to_owned()
        };
        goat2_secret_redaction::redact_text(&text)
    }

    /// Scrubs a tool's output JSON value through session needles and shared credential rules.
    pub fn scrub_output_value(&self, value: &mut Value) {
        self.value_in_place(value);
        goat2_secret_redaction::redact_json_credentials(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scrub_target_drops_secret_path_and_strips_secret_auxiliary_keys() {
        let redaction = ToolRedaction::new("tok-0123456789", None);

        let mut bad_path = json!({"path": "html.render tok-0123456789", "title": "ok"});
        redaction.scrub_target(&mut bad_path);
        assert_eq!(bad_path, Value::Null);

        let mut bad_aux = json!({"path": "html.render", "apiKey": "secret-val", "title": "ok"});
        redaction.scrub_target(&mut bad_aux);
        assert_eq!(bad_aux, json!({"path": "html.render", "title": "ok"}));
    }

    #[test]
    fn scrub_output_meta_drop_if_changed_rejects_shared_ruleset_secrets() {
        let redaction = ToolRedaction::new("tok-0123456789", None);
        assert!(
            redaction
                .scrub_output_meta_drop_if_changed(
                    json!({"threadId": "thr-1", "token": "not-the-session-token"})
                )
                .is_none()
        );
        assert!(
            redaction
                .scrub_output_meta_drop_if_changed(json!({"threadId": "thr-1"}))
                .is_some()
        );
    }
}
