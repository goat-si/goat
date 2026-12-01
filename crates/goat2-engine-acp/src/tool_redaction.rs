//! The parts of an MCP tool call the log keeps (a goat_call target and the compact output
//! metadata) and every tool's final output (owner 2026-12-01: kept in a blob) are agent and tool
//! text: before the item leaves the driver they pass the session's GOAT MCP token, the instance's
//! private home and the shared credential ruleset (goat2-secret-redaction,
//! packages/secret-redaction/rules.json).
//!
//! Ported minimally from the Codex driver's tool-call scrub (goat2-engine-codex src/output.rs
//! OutputRedaction::value_in_place, insert_apart, redact_credentials, scrub_tool_call and
//! scrub_output_meta @2041212dd3f, lane B 13b). They live in lane B's crate and the ACP driver
//! cannot depend on a sibling engine, so sharing them means moving them into a shared crate, which
//! touches lane B's crate; until that move this copy keeps the same rules and replacements. The
//! chunk-aware live stream part of OutputRedaction is not ported (ACP has no live tool output
//! under this rule).

use goat2_contracts::{COMPACT_TOOL_OUTPUT_MAX_BYTES, CompactToolOutput, TurnItemBody};
use serde_json::{Map, Value};

/// What replaces the GOAT MCP credential (the Codex driver's REDACTED_CREDENTIAL).
pub const REDACTED_CREDENTIAL: &str = "[redacted]";
/// What replaces the instance's private home (the Codex driver's home_layout::REDACTED).
pub const REDACTED_HOME: &str = "<instance home>";

/// The strings a session's MCP rows must not show.
#[derive(Debug, Clone, Default)]
pub struct ToolRedaction {
    /// (secret, replacement), longest first.
    needles: Vec<(String, &'static str)>,
}

impl ToolRedaction {
    /// bearer_token: the session's GOAT MCP token; home: the instance's private home, replaced
    /// as given and canonical.
    pub fn new(bearer_token: &str, home: Option<&std::path::Path>) -> Self {
        let mut needles: Vec<(String, &'static str)> = Vec::new();
        if !bearer_token.is_empty() {
            needles.push((bearer_token.to_owned(), REDACTED_CREDENTIAL));
        }
        if let Some(home) = home {
            let canonical = std::fs::canonicalize(home).ok();
            for path in [Some(home.to_path_buf()), canonical].into_iter().flatten() {
                let path = path.to_string_lossy().trim_end_matches('/').to_owned();
                if !path.is_empty() {
                    needles.push((path, REDACTED_HOME));
                }
            }
        }
        needles.sort_by(|(a, _), (b, _)| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        needles.dedup_by(|a, b| a.0 == b.0);
        Self { needles }
    }

    /// Adds additional exact-match secret needles (for example redactable external MCP server
    /// secrets), maintaining longest-first order and deduplication.
    pub fn with_extra_secrets<'a>(mut self, secrets: impl IntoIterator<Item = &'a str>) -> Self {
        for secret in secrets {
            if !secret.is_empty() {
                self.needles.push((secret.to_owned(), REDACTED_CREDENTIAL));
            }
        }
        self.needles
            .sort_by(|(a, _), (b, _)| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        self.needles.dedup_by(|a, b| a.0 == b.0);
        self
    }

    /// `text` with the session's own secrets (its GOAT MCP token, the instance home and extra
    /// secrets) replaced. The shared ruleset is the caller's (goat2_secret_redaction).
    pub fn replace_all(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        'scan: while !rest.is_empty() {
            for (needle, replacement) in &self.needles {
                if rest.starts_with(needle.as_str()) {
                    out.push_str(replacement);
                    rest = &rest[needle.len()..];
                    continue 'scan;
                }
            }
            let c = rest.chars().next().expect("non-empty");
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
        out
    }

    /// Every string and object key of a value with the secrets replaced.
    fn value_in_place(&self, value: &mut Value) {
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
                    insert_apart(map, self.replace_all(&key), v);
                }
            }
            _ => {}
        }
    }

    /// An MCP row's input (a goat_call target) and metadata through the rules. A target either
    /// changes is dropped (no GOAT tool is named by a secret); of html.render's match keys
    /// (crate::mcp_tool::goat_call_target) one either changes is dropped alone, so path and the
    /// other key stay; metadata either changes is kept only while it still reads as the
    /// contract's type within its bound (a replacement can be longer than a short secret it
    /// replaced).
    pub fn scrub_mcp_body(&self, body: &mut TurnItemBody) {
        let TurnItemBody::DynamicTool {
            input, output_meta, ..
        } = body
        else {
            return;
        };
        self.scrub_target(input);
        let Some(meta) = output_meta.as_deref() else {
            return;
        };
        let mut value = serde_json::to_value(meta).unwrap_or(Value::Null);
        if !self.scrub(&mut value) {
            return;
        }
        *output_meta = serde_json::from_value::<CompactToolOutput>(value)
            .ok()
            .filter(|meta| {
                goat2_contracts::compact_tool_output_bytes(meta) <= COMPACT_TOOL_OUTPUT_MAX_BYTES
            })
            .map(Box::new);
    }

    /// Each key of a target through the rules on its own (a credential-named key is judged by its
    /// name): a changed path drops the whole target, any other changed key is removed.
    fn scrub_target(&self, input: &mut Value) {
        let Value::Object(map) = input else {
            if !input.is_null() && self.scrub(input) {
                *input = Value::Null;
            }
            return;
        };
        let mut changed = Vec::new();
        for (key, value) in map.iter() {
            let mut alone = Value::Object(Map::from_iter([(key.clone(), value.clone())]));
            if self.scrub(&mut alone) {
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

    /// Token, home and credential rules over one value; whether anything changed.
    fn scrub(&self, value: &mut Value) -> bool {
        let before = value.clone();
        self.value_in_place(value);
        redact_credentials(value);
        *value != before
    }

    /// A tool's output text through the token, home and credential text rules.
    pub fn scrub_output_text(&self, text: &str) -> String {
        let text = if self.needles.iter().any(|(n, _)| text.contains(n.as_str())) {
            self.replace_all(text)
        } else {
            text.to_owned()
        };
        goat2_secret_redaction::redact_text(&text)
    }

    /// A tool's output value through the rules: every string and key, and the whole value of every
    /// credential-named key.
    pub fn scrub_output_value(&self, value: &mut Value) {
        self.value_in_place(value);
        redact_credentials(value);
    }
}

/// The shared credential ruleset: every string through its text rules, and the whole value of
/// every key that names a credential (apiKey, password, Authorization, ...) replaced.
fn redact_credentials(value: &mut Value) {
    match value {
        Value::String(s) => {
            let redacted = goat2_secret_redaction::redact_text(s);
            if redacted != *s {
                *s = redacted;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact_credentials),
        Value::Object(map) => {
            for (key, mut v) in std::mem::take(map) {
                if goat2_secret_redaction::is_secret_name(&key) && !v.is_null() {
                    v = Value::from(goat2_secret_redaction::replacement());
                } else {
                    redact_credentials(&mut v);
                }
                // A key can be a credential too: it passes the text rules.
                insert_apart(map, goat2_secret_redaction::redact_text(&key), v);
            }
        }
        _ => {}
    }
}

/// Inserts under key, or under the first free "<key> 2", "<key> 3", ... when a key redacted alike
/// is already there, so redaction never merges two entries and loses a value.
fn insert_apart(map: &mut Map<String, Value>, key: String, value: Value) {
    let key = if map.contains_key(&key) {
        (2..)
            .map(|n| format!("{key} {n}"))
            .find(|k| !map.contains_key(k))
            .expect("a free key")
    } else {
        key
    };
    map.insert(key, value);
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::compact_tool_output_bytes;
    use serde_json::json;

    fn body(input: Value, meta: Value) -> TurnItemBody {
        TurnItemBody::DynamicTool {
            tool_name: Some("goat.goat_call".into()),
            input,
            output: None,
            output_omitted: Some(true),
            tool_summary: None,
            output_meta: Some(Box::new(serde_json::from_value(meta).unwrap())),
        }
    }

    fn meta_of(body: &TurnItemBody) -> Option<&CompactToolOutput> {
        match body {
            TurnItemBody::DynamicTool { output_meta, .. } => output_meta.as_deref(),
            _ => None,
        }
    }

    /// Mirrors the Codex driver's scrubbed_metadata_over_the_bound_is_dropped
    /// (goat2-engine-codex tests/output.rs:180-215).
    #[test]
    fn scrubbed_metadata_over_the_bound_is_dropped() {
        let redaction = ToolRedaction::new("session-token-0123456789", None);
        let growth = goat2_secret_redaction::replacement().len() - 1;
        let meta = |pad: usize| json!({"threadId": "thr-1", "token": "x", "pad": "a".repeat(pad)});
        let base = compact_tool_output_bytes(&serde_json::from_value(meta(0)).unwrap());
        let mut at = body(
            Value::Null,
            meta(COMPACT_TOOL_OUTPUT_MAX_BYTES - base - growth),
        );
        redaction.scrub_mcp_body(&mut at);
        let kept = meta_of(&at).expect("kept at the bound");
        assert_eq!(
            compact_tool_output_bytes(kept),
            COMPACT_TOOL_OUTPUT_MAX_BYTES
        );
        assert_eq!(kept.extra["token"], goat2_secret_redaction::replacement());
        let mut over = body(
            Value::Null,
            meta(COMPACT_TOOL_OUTPUT_MAX_BYTES - base - growth + 1),
        );
        redaction.scrub_mcp_body(&mut over);
        assert!(meta_of(&over).is_none());
    }

    #[test]
    fn keys_redacted_alike_stay_apart_and_a_touched_target_is_dropped() {
        let home = std::path::Path::new("/data/provider-homes/grok-2");
        let redaction = ToolRedaction::new("tok-0123456789", Some(home));
        let mut item = body(
            json!({"path": "html.render tok-0123456789"}),
            json!({"threadId": "thr-1", "/data/provider-homes/grok-2/a": 1, "<instance home>/a": 2}),
        );
        redaction.scrub_mcp_body(&mut item);
        let TurnItemBody::DynamicTool { input, .. } = &item else {
            unreachable!()
        };
        assert_eq!(*input, Value::Null);
        let extra = &meta_of(&item).unwrap().extra;
        let values: Vec<&Value> = ["<instance home>/a", "<instance home>/a 2"]
            .iter()
            .map(|k| &extra[*k])
            .collect();
        assert!(
            values.contains(&&json!(1)) && values.contains(&&json!(2)),
            "{extra:?}"
        );
    }

    #[test]
    fn extra_secrets_scrub_real_mcp_secrets_without_poisoning_benign_env_values() {
        use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};

        let servers = [ResolvedExternalMcpServer {
            name: "fs".into(),
            provider_name: "fs_goat".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec![],
                env: [
                    ("DEBUG".to_owned(), "1".to_owned()),
                    ("NODE_ENV".to_owned(), "production".to_owned()),
                    ("API_KEY".to_owned(), "sk-acp-secret-canary-999".to_owned()),
                ]
                .into(),
            },
        }];

        let redaction = ToolRedaction::new("goat-acp-tok-012345", None).with_extra_secrets(
            servers
                .iter()
                .flat_map(ResolvedExternalMcpServer::redactable_secret_values),
        );
        let mut item = body(
            json!({"path": "html.render"}),
            json!({
                "threadId": "thr-1",
                "summary": "step 1 in production leaked sk-acp-secret-canary-999"
            }),
        );
        redaction.scrub_mcp_body(&mut item);
        let kept = meta_of(&item).expect("metadata kept");
        assert_eq!(
            kept.extra["summary"],
            "step 1 in production leaked [redacted]"
        );
    }

    /// A token-shaped key goes through the credential text rules too, and two keys redacted
    /// alike stay apart, each with its value.
    #[test]
    fn a_token_shaped_key_is_redacted_and_kept_apart() {
        let (a, b) = (
            format!("ghp_{}", "A".repeat(36)),
            format!("ghp_{}", "B".repeat(36)),
        );
        let mut value = json!({ a.clone(): 1, b.clone(): 2, "plain": 3 });
        ToolRedaction::new("tok-0123456789", None).scrub_output_value(&mut value);
        let text = value.to_string();
        assert!(
            !text.contains(&a) && !text.contains(&b) && !text.contains("ghp_"),
            "{text}"
        );
        let map = value.as_object().unwrap();
        let mut values = vec![&map["[REDACTED]"], &map["[REDACTED] 2"]];
        values.sort_by_key(|v| v.as_i64());
        assert_eq!(values, [&json!(1), &json!(2)]);
        assert_eq!(map["plain"], json!(3));
    }

    /// The store's re-redaction of a dynamic tool value (goat2-thread-store src/blob.rs
    /// `redact_value` @f523012c5ed) without the read budget, restated: this crate does not depend
    /// on the store. goat2-host tests/acp_output_seal.rs runs the real seal over the same output.
    fn store_reseal(value: &mut Value) {
        match value {
            Value::String(s) => *s = goat2_secret_redaction::redact_text(s),
            Value::Array(items) => items.iter_mut().for_each(store_reseal),
            Value::Object(map) => {
                for (key, mut v) in std::mem::take(map) {
                    if goat2_secret_redaction::is_secret_name(&key) && !v.is_null() {
                        v = Value::from(goat2_secret_redaction::replacement());
                    } else {
                        store_reseal(&mut v);
                    }
                    insert_apart(map, goat2_secret_redaction::redact_text(&key), v);
                }
            }
            _ => {}
        }
    }

    /// A dynamic tool value the engine scrubbed comes out of the store's re-redaction byte for
    /// byte: a credential-named value reads the shared replacement, a session secret under one too.
    #[test]
    fn scrubbed_output_value_is_unchanged_by_the_store_reseal() {
        let home = std::path::Path::new("/data/provider-homes/grok-2");
        let redaction = ToolRedaction::new("tok-0123456789", Some(home))
            .with_extra_secrets(["mcp-secret-value-42"]);
        let mut value = json!({
            "apiKey": "tok-0123456789",
            "password": {"nested": "mcp-secret-value-42"},
            "token": null,
            "Authorization": "Bearer abcdefgh12345678",
            "note": "uses tok-0123456789 and mcp-secret-value-42 at /data/provider-homes/grok-2/x",
            "rows": [{"secret": "x"}, "Authorization: Bearer abcdefgh12345678", "?token=tok-0123456789"],
            "tok-0123456789": "key is the token",
            "text": "{\"apiKey\": \"tok-0123456789\"}\npassword: tok-0123456789",
        });
        redaction.scrub_output_value(&mut value);
        let scrubbed = value.to_string();
        for leak in [
            "tok-0123456789",
            "mcp-secret-value-42",
            "abcdefgh12345678",
            "/data/provider-homes",
        ] {
            assert!(!scrubbed.contains(leak), "{leak} in {scrubbed}");
        }
        let replacement = goat2_secret_redaction::replacement();
        for key in ["apiKey", "password", "Authorization"] {
            assert_eq!(value[key], json!(replacement), "{key}");
        }
        store_reseal(&mut value);
        assert_eq!(value.to_string(), scrubbed);
    }

    /// The session's MCP token reads one form wherever it appears in an output, the Codex
    /// driver's REDACTED_CREDENTIAL (goat2-engine-codex src/output.rs:18, pinned by its
    /// tests/engine.rs `GOAT_TOKEN=[redacted]`): in a plain string, in an assignment and as a
    /// key, text and value alike; the store's re-redaction leaves that form unchanged.
    #[test]
    fn the_session_token_reads_one_form_that_the_store_reseal_keeps() {
        let token = "goat-mcp-TOKEN-0123456789";
        let redaction = ToolRedaction::new(token, None);
        let text = format!("said {token}\napiKey={token}\n{{\"{token}\": 1}}");
        let scrubbed = redaction.scrub_output_text(&text);
        assert_eq!(
            scrubbed,
            format!(
                "said {REDACTED_CREDENTIAL}\napiKey={REDACTED_CREDENTIAL}\n{{\"{REDACTED_CREDENTIAL}\": 1}}"
            )
        );
        assert_eq!(goat2_secret_redaction::redact_text(&scrubbed), scrubbed);

        let mut value = json!({
            "plain": format!("said {token}"),
            "assignment": format!("apiKey={token}"),
            token: "key is the token",
        });
        redaction.scrub_output_value(&mut value);
        assert_eq!(
            value,
            json!({
                "plain": format!("said {REDACTED_CREDENTIAL}"),
                "assignment": format!("apiKey={REDACTED_CREDENTIAL}"),
                REDACTED_CREDENTIAL: "key is the token",
            })
        );
        let before = value.to_string();
        store_reseal(&mut value);
        assert_eq!(value.to_string(), before);
    }
}
