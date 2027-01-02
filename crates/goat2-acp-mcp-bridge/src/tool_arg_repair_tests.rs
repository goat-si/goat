use super::*;

#[test]
fn repairs_provably_safe_trailing_garbage_and_preserves_embedded_braces() {
    for (raw, expected, want_repaired, want_kind) in [
        (r#"{"q":"hello"}"#, json!({"q": "hello"}), false, None),
        (
            r#"{"q":"hello } \"still\" \\"} }"#,
            json!({"q": "hello } \"still\" \\"}),
            true,
            Some(SafeTailKind::SingleCharDelimiter),
        ),
        (
            r#"{"q":"a"}]"#,
            json!({"q": "a"}),
            true,
            Some(SafeTailKind::SingleCharDelimiter),
        ),
        (
            r#"{"q":"a"})"#,
            json!({"q": "a"}),
            true,
            Some(SafeTailKind::SingleCharDelimiter),
        ),
        (
            r#"{"q":"a"}</tool_call>"#,
            json!({"q": "a"}),
            true,
            Some(SafeTailKind::ContentlessMarkup),
        ),
        (
            r#"{"q":"a"}</invoke></function_calls>"#,
            json!({"q": "a"}),
            true,
            Some(SafeTailKind::ContentlessMarkup),
        ),
        (
            r#"{"q":"a"}}</tool_call>"#,
            json!({"q": "a"}),
            true,
            Some(SafeTailKind::DelimiterAndMarkup),
        ),
        (
            r#"{"q":"a"}<tool_description>Search workspace files</tool_description>"#,
            json!({"q": "a"}),
            true,
            Some(SafeTailKind::ToolDescriptionMarkup),
        ),
        (
            r#"{"nested":{"k":"v"}}<description>Read-only lookup</description></tool_call>"#,
            json!({"nested": {"k": "v"}}),
            true,
            Some(SafeTailKind::ToolDescriptionMarkup),
        ),
        (
            r#"{"q":"한글 🚀"}}"#,
            json!({"q": "한글 🚀"}),
            true,
            Some(SafeTailKind::SingleCharDelimiter),
        ),
    ] {
        let out = parse_and_repair_tool_args(raw).unwrap_or_else(|e| panic!("{raw}: {e}"));
        assert_eq!(out.value, expected, "{raw}");
        assert_eq!(out.repaired, want_repaired, "{raw}");
        assert_eq!(out.tail_kind, want_kind, "{raw}");
    }
}

#[test]
fn refuses_duplicate_keys_and_ambiguous_tails_fail_closed() {
    for (raw, expected_code) in [
        (r#"{"a":1,"a":2}"#, "duplicate_key"),
        (r#"{"a":1,"\u0061":2}}"#, "duplicate_key"),
        (r#"{"nested":{"k":1,"k":2}}</tool_call>"#, "duplicate_key"),
        (
            r#"{"q":"a"}<parameter name="limit">10</parameter>"#,
            "ambiguous_tail",
        ),
        (r#"{"q":"a"}</parameter>"#, "ambiguous_tail"),
        (r#"{"q":"a"}</parameter_value>"#, "ambiguous_tail"),
        (r#"{"q":"a"}</tool_arg>"#, "ambiguous_tail"),
        (
            r#"{"q":"a"}<description>limit=10</description>"#,
            "ambiguous_tail",
        ),
        (r#"{"q":"a"}<arg_value>10</arg_value>"#, "ambiguous_tail"),
        (
            r#"{"q":"a"}<invoke name="other"></invoke>"#,
            "ambiguous_tail",
        ),
        (
            r#"{"q":"a"}<description>Use <parameter name="x">1</parameter></description>"#,
            "ambiguous_tail",
        ),
        (r#"{"q":"a"}{"q":"b"}"#, "ambiguous_tail"),
        (r#"{"q":"a"}, {"q":"b"}"#, "ambiguous_tail"),
        (r#"{"q":"a"} extra"#, "ambiguous_tail"),
        (r#"{"q":"a"}2"#, "ambiguous_tail"),
        (r#"{"q":"a"}<description>unclosed"#, "ambiguous_tail"),
        (r#"[{"q":"a"}]"#, "not_an_object"),
        (r#"{"q":"a""#, "unbalanced_object"),
    ] {
        let err = parse_and_repair_tool_args(raw)
            .expect_err(&format!("expected fail-closed error for {raw}"));
        assert_eq!(err.code(), expected_code, "{raw}: {err}");
    }
}

#[test]
fn strips_undeclared_nested_routing_wrapper_keys_with_value_free_telemetry() {
    let mut msg = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": {
            "name": "workspace.search",
            "arguments": r#"{"namespace":"workspace","toolName":"workspace.search","query":"needle","args":{"namespace":"nested_ns","toolName":"nested_tool","secret":"TOP_SECRET_VALUE"}}}</tool_call>"#
        }
    });
    let schema = json!({
        "type": "object",
        "properties": {
            "query": {"type": "string"},
            "args": {"type": "object", "properties": {"secret": {"type": "string"}}}
        }
    });
    let declared = DeclaredKeyPaths::from_input_schema(&schema);
    let report = sanitize_tools_call_message(&mut msg, Some(&declared)).unwrap();
    assert!(report.modified);
    assert!(report.repaired_args);
    assert_eq!(report.tail_kind, Some(SafeTailKind::DelimiterAndMarkup));
    assert_eq!(
        msg["params"]["arguments"],
        json!({"query": "needle", "args": {"secret": "TOP_SECRET_VALUE"}})
    );
    assert_eq!(report.wrapper_strip.stripped.len(), 4);

    let telemetry_text = serde_json::to_string(&report.telemetry_events()).unwrap();
    assert!(telemetry_text.contains("mcp_tool_arg_wrapper_keys_stripped"));
    assert!(telemetry_text.contains("/args/namespace"));
    assert!(telemetry_text.contains("/args/toolName"));
    assert!(!telemetry_text.contains("TOP_SECRET_VALUE"));
    assert!(!telemetry_text.contains("nested_ns"));

    // Schema-declared `namespace` is preserved while undeclared `toolName` is stripped.
    let mut k8s_args = json!({"namespace": "prod", "toolName": "list_pods", "pod": "api"});
    let k8s_schema = DeclaredKeyPaths::from_input_schema(&json!({
        "type": "object",
        "properties": {"namespace": {"type": "string"}, "pod": {"type": "string"}}
    }));
    let stripped = strip_routing_wrapper_keys(&mut k8s_args, Some("k8s"), Some(&k8s_schema));
    assert_eq!(k8s_args, json!({"namespace": "prod", "pod": "api"}));
    assert_eq!(stripped.stripped.len(), 1);
    assert_eq!(stripped.stripped[0].key, "toolName");

    // Dynamic pass-through object schema (`"args": {"type": "object"}`) preserves nested keys.
    let mut dynamic_args = json!({
        "namespace": "stray_top",
        "path": "k8s.pods",
        "args": {"namespace": "prod", "pod": "api"}
    });
    let dynamic_schema = DeclaredKeyPaths::from_input_schema(&json!({
        "type": "object",
        "properties": {"path": {"type": "string"}, "args": {"type": "object"}}
    }));
    let dyn_stripped =
        strip_routing_wrapper_keys(&mut dynamic_args, Some("goat_call"), Some(&dynamic_schema));
    assert_eq!(
        dynamic_args,
        json!({"path": "k8s.pods", "args": {"namespace": "prod", "pod": "api"}})
    );
    assert_eq!(dyn_stripped.stripped.len(), 1);
    assert_eq!(dyn_stripped.stripped[0].pointer, "/namespace");
}

#[test]
fn fuzz_corpus_never_panics_and_never_accepts_duplicate_keys_or_parameter_tags() {
    let mut seed: u64 = 0xA11C_E55E_0001_0009;
    let mut next = || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        seed
    };
    let tails = [
        "",
        "}",
        "]",
        ")",
        "</tool_call>",
        "}</invoke>",
        "<tool_description>safe docs</tool_description>",
        "<parameter name=\"x\">1</parameter>",
        "<arg>evil</arg>",
        "{\"extra\":1}",
        " trailing",
        "<description>bad <param>1</param></description>",
    ];
    for i in 0..128usize {
        let dup = next() % 3 == 0;
        let tail = tails[(next() as usize) % tails.len()];
        let body = if dup {
            format!(r#"{{"k":{i},"k":{}}}"#, i + 1)
        } else {
            format!(r#"{{"k":{i},"s":"v }} \\\" {i}"}}"#)
        };
        let candidate = format!("{body}{tail}");
        let res = parse_and_repair_tool_args(&candidate);
        if dup {
            assert_eq!(res.unwrap_err().code(), "duplicate_key", "{candidate}");
        } else if tail.contains("parameter")
            || tail.contains("<arg>")
            || tail.contains("<param>")
            || tail.contains("extra")
            || tail.contains("trailing")
        {
            assert_eq!(res.unwrap_err().code(), "ambiguous_tail", "{candidate}");
        } else {
            let ok = res.unwrap_or_else(|e| panic!("{candidate}: {e}"));
            assert_eq!(ok.value["k"], i);
            assert_eq!(ok.repaired, !tail.is_empty());
        }
    }
}
