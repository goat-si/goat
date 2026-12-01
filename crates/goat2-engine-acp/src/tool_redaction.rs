//! The parts of an MCP tool call the log keeps (a goat_call target and the compact output
//! metadata) and every tool's final output (owner 2026-12-01: kept in a blob) are agent and tool
//! text: before the item leaves the driver they pass the session's GOAT MCP token, the instance's
//! private home and the shared credential ruleset (`goat2-secret-redaction`,
//! `packages/secret-redaction/rules.json`).
//!
//! Shared implementation lives in `goat2_engine_api::tool_redaction`.

pub use goat2_engine_api::tool_redaction::{REDACTED_CREDENTIAL, REDACTED_HOME, ToolRedaction};

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{
        COMPACT_TOOL_OUTPUT_MAX_BYTES, CompactToolOutput, TurnItemBody, compact_tool_output_bytes,
    };
    use serde_json::{Value, json};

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
                    goat2_secret_redaction::insert_apart(
                        map,
                        goat2_secret_redaction::redact_text(&key),
                        v,
                    );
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
