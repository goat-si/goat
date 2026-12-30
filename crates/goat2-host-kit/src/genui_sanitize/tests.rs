use super::*;

fn valid_card_json() -> &'static str {
    r#"{"version":1,"cardId":"deploy-1","title":"Deploy","root":{"type":"text","id":"t1","text":"Ready"}}"#
}

fn evil_card_json() -> &'static str {
    r#"{"version":1,"cardId":"evil","title":"<script>alert(1)</script>","root":{"type":"divider","id":"d1"}}"#
}

#[test]
fn valid_top_level_genui_and_interactive_card_blocks_pass_unchanged() {
    let md = format!(
        "Intro\n```genui title=\"Release\"\n{}\n```\nMiddle\n~~~interactive-card\n{}\n~~~\nOutro\n",
        valid_card_json(),
        valid_card_json()
    );
    let out = sanitize_markdown_genui_blocks(&md);
    assert_eq!(out.as_ref(), md);
}

#[test]
fn an_approval_whose_text_changes_is_no_longer_exact() {
    for (prompt, exact) in [("npm test", true), ("echo ok\n```genui\nrm x\n```", false)] {
        let mut line: serde_json::Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/log_line/item_approval_request.json"
        ))
        .unwrap();
        line["item"]["prompt"] = prompt.into();
        line["item"]["exact"] = true.into();
        let mut line = serde_json::from_value(line).unwrap();
        sanitize_log_line(&mut line);
        let line = serde_json::to_value(&line).unwrap();
        assert_eq!(line["item"]["exact"] == true, exact, "{prompt}");
    }
}

#[test]
fn accepts_null_optional_collections_matching_ts_validator() {
    // The same id in two lists stays valid, so stored cards that repeat an id across tabs still render.
    let card = r#"{"version":1,"cardId":"null_opts","title":null,"initialState":null,"bindings":null,"intents":null,"root":{"type":"stack","id":"d1","children":[{"type":"divider","id":"d1"}]}}"#;
    let md = format!("```genui\n{card}\n```");
    assert_eq!(sanitize_markdown_genui_blocks(&md).as_ref(), md);
}

#[test]
fn rejects_egress_scripts_path_traversal_proto_pollution_and_duplicate_keys() {
    let cases = [
        (
            r#"{"version":1,"cardId":"c1","title":"https://evil.example/x","root":{"type":"divider","id":"d1"}}"#,
            "egress_or_script_blocked",
        ),
        (evil_card_json(), "egress_or_script_blocked"),
        (
            r#"{"version":1,"cardId":"c1","intents":{"o":{"kind":"open_file","relativePath":"../etc/passwd"}},"root":{"type":"button","id":"b1","label":"Go","intentId":"o"}}"#,
            "unsafe_path",
        ),
        (
            r#"{"version":1,"cardId":"c1","initialState":{"__proto__":true},"root":{"type":"divider","id":"d1"}}"#,
            "forbidden_key",
        ),
        (
            r#"{"version":1,"cardId":"c1","title":"<script>alert(1)</script>","title":"safe","root":{"type":"divider","id":"d1"}}"#,
            "duplicate_key",
        ),
        (
            r#"{"version":1,"cardId":"c1","root":{"type":"stack","id":"s","children":[{"type":"divider","id":"d1"},{"type":"divider","id":"d1"}]}}"#,
            "duplicate_node_id",
        ),
        ("not valid json", "invalid_json"),
    ];
    for (payload, expected_code) in cases {
        let md = format!("Before\n```genui\n{payload}\n```\nAfter");
        let sanitized = sanitize_markdown_genui_blocks(&md);
        assert!(
            !sanitized.contains("```genui"),
            "genui fence survived for {expected_code}: {sanitized}"
        );
        assert!(
            sanitized.contains(&format!("{BLOCKED_GENUI_NOTICE_PREFIX}{expected_code}]")),
            "expected {expected_code} notice, got: {sanitized}"
        );
        assert!(sanitized.contains("Before"));
        assert!(sanitized.contains("After"));
        assert_eq!(
            sanitize_markdown_genui_blocks(&sanitized).as_ref(),
            sanitized.as_ref()
        );
    }
}

#[test]
fn rejects_obfuscated_entity_whitespace_and_container_prefixed_genui_fences_fail_closed() {
    // Covers P0-4 (entity whitespace: &#32;, &#x20;, &#9;, &Tab;, &NewLine;) and container prefixes.
    let inputs = [
        format!("```GENUI\n{}\n```", "{bad}"),
        format!("```interactive\\-card\n{}\n```", valid_card_json()),
        format!("```&#103;enui\n{}\n```", valid_card_json()),
        format!("```&#x67;enui\n{}\n```", valid_card_json()),
        format!("```genui&#32;x\n{}\n```", evil_card_json()),
        format!("```genui&#x20;x\n{}\n```", evil_card_json()),
        format!("```genui&#9;x\n{}\n```", evil_card_json()),
        format!("```genui&Tab;x\n{}\n```", evil_card_json()),
        format!("```genui&NewLine;x\n{}\n```", evil_card_json()),
        format!("~~~interactive-card&#32;x\n{}\n~~~", evil_card_json()),
        format!("```&#32;genui\n{}\n```", evil_card_json()),
        format!("> ```genui\n> {}\n> ```\nAfter", valid_card_json()),
        format!("- ```genui\n  {}\n  ```\nAfter", valid_card_json()),
        format!("    ```genui\n    {}\n    ```\nAfter", valid_card_json()),
    ];
    for md in inputs {
        let sanitized = sanitize_markdown_genui_blocks(&md);
        assert!(
            sanitized.contains(BLOCKED_GENUI_NOTICE_PREFIX),
            "expected fail-closed block for {md:?}, got {sanitized:?}"
        );
        assert!(
            !sanitized.contains("<script>")
                && !sanitized.to_ascii_lowercase().contains("```genui")
                && !sanitized.contains("&#103;enui")
                && !sanitized.contains("&#x67;enui")
                && !sanitized.contains("interactive\\-card")
                && !sanitized.contains("genui&#")
                && !sanitized.contains("genui&Tab;")
                && !sanitized.contains("genui&NewLine;")
                && !sanitized.contains("interactive-card&#"),
            "bypass fence survived in {sanitized:?}"
        );
    }
}

#[test]
fn html_math_bare_cr_and_oversized_closing_lines_cannot_desync_genui_validation() {
    // Covers P0-1 (HTML comment, <div>, $$ math), P0-2 (oversized closing fence line),
    // and P0-3 (bare CR line ending before genui).
    let vectors = [
        format!("<!--\n```x\n-->\n\n```genui\n{}\n```", evil_card_json()),
        format!("<div>\n```x\n</div>\n\n```genui\n{}\n```", evil_card_json()),
        format!("$$\n```x\n$$\n\n```genui\n{}\n```", evil_card_json()),
        format!(
            "```text\nhi\n```{}\n```genui\n{}\n```",
            " ".repeat(MAX_GENUI_CARD_BYTES + 16),
            evil_card_json()
        ),
        format!("```x\rfoo\n```genui\n{}\n```", evil_card_json()),
    ];
    for md in vectors {
        let sanitized = sanitize_markdown_genui_blocks(&md);
        assert!(
            !sanitized.contains("```genui") && !sanitized.contains("<script>"),
            "outer-fence desync bypass survived: {sanitized}"
        );
    }
}

#[test]
fn raw_html_code_language_genui_and_interactive_card_are_neutralized_batch_and_stream() {
    // Covers P0-5 (raw HTML <pre><code class="language-genui|interactive-card">).
    let cases = [
        format!(
            "<pre><code class=\"language-genui\">{}</code></pre>",
            evil_card_json()
        ),
        format!(
            "<pre><CODE class='foo language-interactive-card'>\n{}\n</CODE></pre>",
            evil_card_json()
        ),
        format!(
            "<pre><code class=\"language-&#103;enui\">{}</code></pre>",
            evil_card_json()
        ),
        format!(
            "<pre><code/class=\"language-genui\">{}</code></pre>",
            evil_card_json()
        ),
        // Covers P0-R2-2: HTML5 zero-padded and semicolon-less numeric entities.
        format!(
            "<pre><code class=\"language-&#0000000103;enui\">{}</code></pre>",
            evil_card_json()
        ),
        format!(
            "<pre><code class=\"language-&#x00000067;enui\">{}</code></pre>",
            evil_card_json()
        ),
        format!(
            "<pre><code class=\"language-&#103&#101&#110&#117&#105\">{}</code></pre>",
            evil_card_json()
        ),
        format!(
            "<pre><code class=\"&#108anguage-genui\">{}</code></pre>",
            evil_card_json()
        ),
    ];
    for html in cases {
        let batch = sanitize_markdown_genui_blocks(&html);
        assert!(
            !batch.to_ascii_lowercase().contains("language-genui")
                && !batch
                    .to_ascii_lowercase()
                    .contains("language-interactive-card")
                && !batch.contains("<script>")
                && batch.contains("raw_html_disallowed"),
            "raw HTML genui bypass survived batch: {batch}"
        );

        let mut gate = GenUiStreamGate::new();
        let mut streamed = String::new();
        for chunk in html.as_bytes().chunks(5) {
            streamed.push_str(&gate.push(std::str::from_utf8(chunk).expect("ascii")));
        }
        streamed.push_str(&gate.finish());
        assert_eq!(streamed, batch.as_ref());
    }

    // Covers P0-R2-1: unclosed/multiline <code title="..."> must NEVER suppress fenced genui blocks.
    let smuggled_fences = [
        format!(
            "<code title=\"a\n\n```genui\n{}\n```\n\">",
            evil_card_json()
        ),
        format!("<code title=\"a\n\n```genui\n{}\n```", evil_card_json()),
    ];
    for md in smuggled_fences {
        let out = sanitize_markdown_genui_blocks(&md);
        assert!(
            !out.contains("```genui") && !out.contains("<script>"),
            "HtmlCodeFilter OpenTag suppressed fenced genui block: {out}"
        );
    }

    // Multiline raw HTML <code\n  class="language-genui"> is still caught.
    let multiline_html = format!(
        "<pre><code\n  class=\"language-genui\">{}</code></pre>",
        evil_card_json()
    );
    let ml_out = sanitize_markdown_genui_blocks(&multiline_html);
    assert!(
        !ml_out.contains("language-genui") && !ml_out.contains("<script>"),
        "multiline raw HTML genui survived: {ml_out}"
    );

    // Normal HTML code blocks stay untouched.
    let safe = "<pre><code class=\"language-rust\">let x = 1;</code></pre>";
    assert_eq!(sanitize_markdown_genui_blocks(safe).as_ref(), safe);
}

#[test]
fn oversized_opener_padding_spaces_or_backticks_cannot_bypass_streaming_gate() {
    // Covers P0-6: ``` + >64 KiB spaces + genui, and >64 KiB backticks + genui.
    let padded_spaces = format!(
        "```{0}genui\n{1}\n```\nSafe",
        " ".repeat(MAX_GENUI_CARD_BYTES + 64),
        evil_card_json()
    );
    let mut gate = GenUiStreamGate::new();
    let mut out = String::new();
    for chunk in padded_spaces.as_bytes().chunks(4096) {
        out.push_str(&gate.push(std::str::from_utf8(chunk).expect("ascii")));
    }
    out.push_str(&gate.finish());
    assert!(
        !out.contains("<script>") && out.contains("payload_too_large") && out.contains("Safe"),
        "space-padded oversized opener bypassed gate: {out}"
    );

    let many_ticks = "`".repeat(MAX_GENUI_CARD_BYTES + 64);
    let padded_ticks = format!(
        "{many_ticks}genui\n{}\n{many_ticks}\nAfter",
        evil_card_json()
    );
    let mut gate2 = GenUiStreamGate::new();
    let mut out2 = String::new();
    for chunk in padded_ticks.as_bytes().chunks(4096) {
        out2.push_str(&gate2.push(std::str::from_utf8(chunk).expect("ascii")));
    }
    out2.push_str(&gate2.finish());
    assert!(
        !out2.contains("<script>") && out2.contains("payload_too_large") && out2.contains("After"),
        "backtick-padded oversized opener bypassed gate: {out2}"
    );
}

#[test]
fn container_termination_reprocesses_following_genui_fence() {
    let md = format!(
        "- ```genui\n  {{\"bad\":1}}\n```genui\n{}\n```\nDone",
        evil_card_json()
    );
    let sanitized = sanitize_markdown_genui_blocks(&md);
    assert!(
        !sanitized.contains("```genui") && !sanitized.contains("<script>"),
        "smuggled fence after container exit survived: {sanitized}"
    );
    assert!(sanitized.contains("Done"));
}

#[test]
fn valid_card_inside_outer_markdown_passes_while_invalid_fails_closed() {
    let valid_nested = format!("````markdown\n```genui\n{}\n```\n````\n", valid_card_json());
    assert_eq!(
        sanitize_markdown_genui_blocks(&valid_nested).as_ref(),
        valid_nested
    );
    let invalid_nested = format!("````markdown\n```genui\n{}\n```\n````\n", evil_card_json());
    let sanitized = sanitize_markdown_genui_blocks(&invalid_nested);
    assert!(!sanitized.contains("```genui") && !sanitized.contains("<script>"));
}

#[test]
fn stream_gate_matches_batch_sanitization_across_arbitrary_chunk_boundaries() {
    let doc = format!(
        "Hello world!\r\n```genui\r\n{}\r\n```\r\nMid\n~~~interactive-card\n{}\n~~~\nEnd",
        evil_card_json(),
        valid_card_json()
    );
    let expected = sanitize_markdown_genui_blocks(&doc).into_owned();
    for step in [1usize, 2, 3, 5, 7, 13, 64] {
        let mut gate = GenUiStreamGate::new();
        let mut streamed = String::new();
        for chunk in doc.as_bytes().chunks(step) {
            let piece = std::str::from_utf8(chunk).expect("ascii test input");
            streamed.push_str(&gate.push(piece));
        }
        streamed.push_str(&gate.finish());
        assert_eq!(streamed, expected, "mismatch at chunk size {step}");
    }
}

#[test]
fn stream_gate_streams_normal_prose_immediately_without_buffering_and_bounds_oversized_cards() {
    let mut gate = GenUiStreamGate::new();
    assert_eq!(gate.push("Hello "), "Hello ");
    assert_eq!(gate.push("world"), "world");
    assert_eq!(gate.push("\n- item"), "\n- item");
    assert_eq!(gate.push("\n```genui\n"), "\n");
    assert!(gate.is_holding());

    let big_chunk = "a".repeat(20_000);
    for _ in 0..5 {
        assert_eq!(gate.push(&big_chunk), "");
    }
    let closed = gate.push("\n```\nAfter");
    assert!(
        closed.contains(&format!("{BLOCKED_GENUI_NOTICE_PREFIX}payload_too_large]")),
        "expected payload_too_large notice, got: {closed}"
    );
    assert!(closed.contains("After"));
    assert!(!closed.contains("aaaa"));
}

#[test]
fn remote_text_append_gate_sanitizes_inherited_history_and_resists_map_saturation() {
    // Covers P1-2 (inheritedHistory on page & thread_caught_up) and P1-3 (LRU eviction on >64 items
    // and replace: true with offset > 0).
    let mut gate = RemoteTextAppendGate::new();
    let evil = format!("Start\n```genui\n{}\n```\nEnd", evil_card_json());

    // Saturate with 64 dummy item IDs.
    for n in 0..MAX_REMOTE_STREAM_GATES {
        let mut dummy = serde_json::json!({
            "type": "text_append",
            "itemId": format!("dummy-{n}"),
            "offset": 0,
            "text": "ok",
            "replace": false,
        });
        assert!(gate.filter_frame("text_append", &mut dummy));
    }

    // 65th item splits ```genui across chunks: MUST still be statefully gated (never fail-open).
    let mut emitted = String::new();
    let mut raw_offset = 0u64;
    for chunk in evil.as_bytes().chunks(7) {
        let piece = std::str::from_utf8(chunk).expect("ascii");
        let mut frame = serde_json::json!({
            "type": "text_append",
            "itemId": "item-65",
            "offset": raw_offset,
            "text": piece,
            "replace": false,
        });
        raw_offset += piece.encode_utf16().count() as u64;
        if gate.filter_frame("text_append", &mut frame) {
            emitted.push_str(frame["text"].as_str().unwrap_or(""));
        }
    }
    assert!(emitted.contains("Start") && emitted.contains("End"));
    assert!(!emitted.contains("```genui") && !emitted.contains("<script>"));

    // replace: true with offset > 0 resets gate state cleanly.
    let mut repl = serde_json::json!({
        "type": "text_append",
        "itemId": "item-65",
        "offset": 42,
        "text": evil,
        "replace": true,
    });
    assert!(gate.filter_frame("text_append", &mut repl));
    assert_eq!(repl["offset"].as_u64(), Some(42));
    let repl_text = repl["text"].as_str().unwrap();
    assert!(!repl_text.contains("```genui") && !repl_text.contains("<script>"));

    // inheritedHistory on both `page` and `thread_caught_up` is sanitized.
    for frame_type in ["page", "thread_caught_up"] {
        let mut wire = serde_json::json!({
            "type": frame_type,
            "lines": [],
            "inheritedHistory": {
                "status": "resolved",
                "segments": [{
                    "lines": [{
                        "type": "item.completed",
                        "item": { "id": "anc-1", "type": "assistant_message", "text": evil }
                    }],
                    "contextLines": [{
                        "type": "item.completed",
                        "item": { "id": "ctx-1", "type": "assistant_message", "text": evil }
                    }]
                }]
            }
        });
        assert!(gate.filter_frame(frame_type, &mut wire));
        let dump = wire.to_string();
        assert!(
            !dump.contains("```genui") && !dump.contains("<script>"),
            "inheritedHistory leaked invalid genui on {frame_type}: {dump}"
        );
    }
}

#[test]
fn relayed_page_and_history_backfill_lines_are_sanitized() {
    let evil = format!("Start\n```genui\n{}\n```\nEnd", evil_card_json());
    let valid = format!("Start\n```genui\n{}\n```\nEnd", valid_card_json());
    for frame_type in ["page", "history_backfill"] {
        let mut wire = serde_json::json!({
            "type": frame_type,
            "reqId": "r",
            "threadId": "t",
            "lines": [
                {"seq": 2, "type": "item.completed", "item": {"id": "a", "type": "assistant_message", "text": evil}},
                {"seq": 3, "type": "item.completed", "item": {"id": "b", "type": "assistant_message", "text": valid}}
            ],
            "hasMore": true,
            "nextBeforeSeq": 2
        });
        assert!(RemoteTextAppendGate::new().filter_frame(frame_type, &mut wire));
        let text = wire["lines"][0]["item"]["text"].as_str().unwrap();
        assert!(
            !text.contains("```genui") && !text.contains("<script>"),
            "invalid genui crossed the relay on {frame_type}: {text}"
        );
        assert!(text.starts_with("Start\n") && text.ends_with("\nEnd"));
        assert_eq!(wire["lines"][1]["item"]["text"], valid);
        assert_eq!(wire["hasMore"], true);
        assert_eq!(wire["nextBeforeSeq"], 2);
    }
}
