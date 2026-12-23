use super::*;
use serde_json::{Value, json};

fn parse_env(raw: &str) -> Value {
    serde_json::from_str(raw).expect("FFI must always return valid JSON envelope")
}

#[test]
fn wire_sort_priority_threads_round_trip_and_errors() {
    let payload = json!({
        "schemaVersion": 1,
        "nowMs": 10_000,
        "candidates": [
            {
                "environmentId": "env1",
                "threadId": "t_active",
                "createdAtMs": 1_000,
                "updatedAtMs": 2_000
            },
            {
                "environmentId": "env1",
                "threadId": "t_working",
                "createdAtMs": 1_000,
                "updatedAtMs": 3_000,
                "runtimeStatus": "running"
            },
            {
                "environmentId": "env1",
                "threadId": "t_approval",
                "createdAtMs": 1_000,
                "updatedAtMs": 4_000,
                "hasPendingApprovals": true
            },
            {
                "environmentId": "env1",
                "threadId": "t_snoozed",
                "createdAtMs": 1_000,
                "updatedAtMs": 5_000,
                "snoozedUntilMs": 20_000
            }
        ],
        "holds": {
            "env1:t_active": {
                "heldSettledOverride": "none",
                "released": false
            }
        }
    });

    let out = parse_env(&wire_sort_priority_threads_json(payload.to_string()));
    assert_eq!(out["schemaVersion"], 1);
    assert_eq!(out["ok"], true);
    let priority = out["data"]["priority"].as_array().expect("priority array");
    assert_eq!(priority.len(), 3);
    assert_eq!(priority[0]["threadId"], "t_approval");
    assert_eq!(priority[1]["threadId"], "t_working");
    assert_eq!(priority[2]["threadId"], "t_active");
    assert_eq!(out["data"]["snoozed"], json!(["env1:t_snoozed"]));
    assert_eq!(out["data"]["counts"]["needsYou"], 1);
    assert_eq!(out["data"]["counts"]["working"], 1);
    assert_eq!(out["data"]["counts"]["unread"], 1);

    let bad_json = parse_env(&wire_sort_priority_threads_json("{not json".to_owned()));
    assert_eq!(bad_json["ok"], false);
    assert_eq!(bad_json["error"]["code"], "invalid_json");

    let bad_ver = parse_env(&wire_sort_priority_threads_json(
        json!({ "schemaVersion": 99, "nowMs": 0 }).to_string(),
    ));
    assert_eq!(bad_ver["ok"], false);
    assert_eq!(bad_ver["error"]["code"], "unsupported_schema_version");

    let neg_count = parse_env(&wire_sort_priority_threads_json(
        json!({
            "nowMs": 0,
            "candidates": [{
                "environmentId": "e1",
                "threadId": "t1",
                "pendingGuestMessageCount": -1
            }]
        })
        .to_string(),
    ));
    assert_eq!(neg_count["ok"], false);
    assert_eq!(neg_count["error"]["code"], "invalid_input");

    let missing_env = parse_env(&wire_sort_priority_threads_json(
        json!({ "nowMs": 0, "candidates": [{ "threadId": "t1" }] }).to_string(),
    ));
    assert_eq!(missing_env["ok"], false);
    assert_eq!(missing_env["error"]["code"], "invalid_input");

    // Tri-state Option<Option<i64>> parity: omitted vs explicit null vs present value.
    let tristate = parse_env(&wire_sort_priority_threads_json(
        json!({
            "nowMs": 10_000,
            "candidates": [
                {
                    "environmentId": "e1",
                    "threadId": "t_omitted_server_visited",
                    "createdAtMs": 1_000,
                    "wokeAtMs": 5_000,
                    "localLastVisitedAtMs": 2_000
                },
                {
                    "environmentId": "e1",
                    "threadId": "t_null_server_visited",
                    "createdAtMs": 1_000,
                    "wokeAtMs": 5_000,
                    "serverLastVisitedAtMs": null,
                    "localLastVisitedAtMs": 9_000
                },
                {
                    "environmentId": "e1",
                    "threadId": "t_present_server_visited",
                    "createdAtMs": 1_000,
                    "wokeAtMs": 5_000,
                    "serverLastVisitedAtMs": 9_000,
                    "localLastVisitedAtMs": 1_000
                }
            ]
        })
        .to_string(),
    ));
    assert_eq!(tristate["ok"], true);
    let prio = tristate["data"]["priority"].as_array().expect("priority");
    assert_eq!(prio.len(), 1);
    assert_eq!(prio[0]["threadId"], "t_null_server_visited");
}

#[test]
fn wire_classify_rpc_error_round_trip_and_errors() {
    let payload = json!({
        "schema_version": 1,
        "rawMessage": "PenTransport outbound queue full while writing",
        "subsystem": "pen_transport",
        "httpStatus": 429
    });
    let out = parse_env(&wire_classify_rpc_error_json(payload.to_string()));
    assert_eq!(out["schemaVersion"], 1);
    assert_eq!(out["ok"], true);
    assert_eq!(out["data"]["kind"], "outbound_queue_full");
    assert_eq!(out["data"]["retryable"], true);
    assert_eq!(out["data"]["localizationKey"], "error.transport.queue_full");

    let unauth = parse_env(&wire_classify_rpc_error_json(
        json!({ "httpStatus": 401 }).to_string(),
    ));
    assert_eq!(unauth["ok"], true);
    assert_eq!(unauth["data"]["kind"], "unauthorized");
    assert_eq!(unauth["data"]["retryability"], "reauth_required");

    let bad_status = parse_env(&wire_classify_rpc_error_json(
        json!({ "httpStatus": -5 }).to_string(),
    ));
    assert_eq!(bad_status["ok"], false);
    assert_eq!(bad_status["error"]["code"], "invalid_input");

    let high_status = parse_env(&wire_classify_rpc_error_json(
        json!({ "httpStatus": 70_000 }).to_string(),
    ));
    assert_eq!(high_status["ok"], false);
    assert_eq!(high_status["error"]["code"], "invalid_input");

    let bad_json = parse_env(&wire_classify_rpc_error_json("[]".to_owned()));
    assert_eq!(bad_json["ok"], false);
    assert_eq!(bad_json["error"]["code"], "invalid_json");
}

#[test]
fn wire_redact_diagnostics_text_and_json_scrub_secrets() {
    let synthetic_tok = [
        "eyJ",
        "hbGciOiJub25lIn0",
        ".",
        "eyJ",
        "zdWIiOiJ0ZXN0In0",
        ".",
        "c2lnbmF0dXJlMTIz",
    ]
    .concat();
    let header = format!("Authorization: Bearer {synthetic_tok}");
    let scrubbed_text = wire_redact_diagnostics_text(header);
    assert!(scrubbed_text.contains("[REDACTED]"));
    assert!(!scrubbed_text.contains("hbGciOiJub25lIn0"));

    let key = format!("{}_{}", "refresh", "token");
    let raw_json = format!(r#"{{"{key}":"tok_secret_value_12345","threadId":"thr_42"}}"#);
    let scrubbed_json = wire_redact_diagnostics_json(raw_json);
    let parsed: Value = serde_json::from_str(&scrubbed_json).expect("valid scrubbed JSON");
    assert_eq!(parsed[&key], "[REDACTED]");
    assert_eq!(parsed["threadId"], "thr_42");

    // Non-JSON string falls back safely to text redaction without failing.
    let fallback = wire_redact_diagnostics_json(format!(
        "GET https://example.com?{}=secret_998877",
        "access_token"
    ));
    assert!(fallback.contains("[REDACTED]"));
    assert!(!fallback.contains("secret_998877"));
}

#[test]
fn wire_parse_host_scoped_id_handles_scoped_escaped_remote_fleet_and_empty() {
    let scoped = parse_env(&wire_parse_host_scoped_id_json("env-1::thr_9".to_owned()));
    assert_eq!(scoped["ok"], true);
    assert_eq!(scoped["data"]["isScoped"], true);
    assert_eq!(scoped["data"]["environmentId"], "env-1");
    assert_eq!(scoped["data"]["threadId"], "thr_9");
    assert_eq!(scoped["data"]["canonicalId"], "env-1::thr_9");

    let escaped = parse_env(&wire_parse_host_scoped_id_json(
        "::$5:a::b:thr_7".to_owned(),
    ));
    assert_eq!(escaped["ok"], true);
    assert_eq!(escaped["data"]["isScoped"], true);
    assert_eq!(escaped["data"]["environmentId"], "a::b:");
    assert_eq!(escaped["data"]["threadId"], "thr_7");
    assert_eq!(escaped["data"]["canonicalId"], "::$5:a::b:thr_7");

    let remote_scoped = parse_env(&wire_parse_host_scoped_id_json(
        "env-1::goat2-remote:mac-studio:thr_5".to_owned(),
    ));
    assert_eq!(remote_scoped["ok"], true);
    assert_eq!(
        remote_scoped["data"]["remoteMachine"]["nodeId"],
        "mac-studio"
    );
    assert_eq!(remote_scoped["data"]["remoteMachine"]["threadId"], "thr_5");

    let fleet = parse_env(&wire_parse_host_scoped_id_json(
        "goat2-fleet-remote:env-1:node-2".to_owned(),
    ));
    assert_eq!(fleet["ok"], true);
    assert_eq!(fleet["data"]["isScoped"], false);
    assert_eq!(fleet["data"]["fleetRemoteKey"]["environmentId"], "env-1");
    assert_eq!(fleet["data"]["fleetRemoteKey"]["nodeId"], "node-2");

    let scoped_fleet = parse_env(&wire_parse_host_scoped_id_json(
        "goat2-fleet-remote:env-1:node-2::thr_9".to_owned(),
    ));
    assert_eq!(scoped_fleet["ok"], true);
    assert_eq!(scoped_fleet["data"]["isScoped"], true);
    assert_eq!(
        scoped_fleet["data"]["fleetRemoteKey"]["environmentId"],
        "env-1"
    );
    assert_eq!(scoped_fleet["data"]["fleetRemoteKey"]["nodeId"], "node-2");
    assert_eq!(scoped_fleet["data"]["threadId"], "thr_9");

    let ctrl_char = parse_env(&wire_parse_host_scoped_id_json(
        "env-1\n::thr_1\0".to_owned(),
    ));
    assert_eq!(ctrl_char["ok"], false);
    assert_eq!(ctrl_char["error"]["code"], "invalid_input");

    let empty = parse_env(&wire_parse_host_scoped_id_json("   ".to_owned()));
    assert_eq!(empty["ok"], false);
    assert_eq!(empty["error"]["code"], "invalid_input");
}

#[test]
fn wire_format_relative_time_round_trip_and_invalid_timestamp() {
    let now_ms = 1_700_000_000_000_i64;
    let iso = "2023-11-14T22:08:20Z".to_owned(); // 5 minutes before 1_700_000_000_000 (22:13:20Z)
    let out = parse_env(&wire_format_relative_time_json(iso, now_ms));
    assert_eq!(out["schemaVersion"], 1);
    assert_eq!(out["ok"], true);
    assert_eq!(out["data"]["timestampMs"], 1_699_999_700_000_i64);
    assert_eq!(out["data"]["bucket"]["kind"], "minutes_ago");
    assert_eq!(out["data"]["bucket"]["minutes"], 5);
    assert_eq!(out["data"]["compactLabel"], "5m");
    assert_eq!(out["data"]["msUntilChange"], 60_000);

    let invalid = parse_env(&wire_format_relative_time_json(
        "not-a-timestamp".to_owned(),
        now_ms,
    ));
    assert_eq!(invalid["ok"], false);
    assert_eq!(invalid["error"]["code"], "invalid_timestamp");
}

#[test]
fn rich_extract_segments_and_route_fence_round_trip() {
    let md = "Hello\n\n```chart-json mode=wide title=\"Metrics\"\n{\"type\":\"bar\"}\n```\n\nTail";
    let extracted = parse_env(&rich_extract_segments_json(md.to_owned()));
    assert_eq!(extracted["ok"], true);
    assert_eq!(extracted["data"]["endsInsideOpenFence"], false);
    let segments = extracted["data"]["segments"]
        .as_array()
        .expect("segments array");
    assert_eq!(segments.len(), 3);
    assert_eq!(segments[0]["type"], "markdown");
    assert_eq!(segments[1]["type"], "richBlock");
    assert_eq!(segments[1]["kind"], "chart-json");
    assert_eq!(segments[1]["meta"]["displayMode"], "wide");
    assert_eq!(segments[1]["meta"]["title"], "Metrics");
    assert_eq!(segments[2]["type"], "markdown");

    let routed = parse_env(&rich_route_fence_json(
        Some("live-html mode=wide compact title=\"Preview\"".to_owned()),
        true,
        true,
        true,
    ));
    assert_eq!(routed["ok"], true);
    assert_eq!(routed["data"]["route"], "live-html");
    assert_eq!(routed["data"]["kind"], "live-html");
    assert_eq!(routed["data"]["language"], "live-html");
    assert_eq!(routed["data"]["meta"]["displayMode"], "wide");
    assert_eq!(routed["data"]["meta"]["compact"], true);
    assert_eq!(routed["data"]["meta"]["title"], "Preview");

    let unbudgeted_genui = parse_env(&rich_route_fence_json(
        Some("genui".to_owned()),
        true,
        true,
        false,
    ));
    assert_eq!(unbudgeted_genui["data"]["route"], "code");
    assert_eq!(unbudgeted_genui["data"]["kind"], "gen-ui");

    let empty_info = parse_env(&rich_route_fence_json(None, true, true, true));
    assert_eq!(empty_info["data"]["route"], "code");
    assert!(empty_info["data"]["language"].is_null());
}

#[test]
fn rich_validate_genui_card_accepts_valid_and_rejects_invalid_or_streaming() {
    let valid_card = json!({
        "version": 1,
        "cardId": "card-1",
        "title": "Deploy Status",
        "root": {
            "type": "text",
            "id": "t1",
            "text": "All checks green"
        }
    });
    let ok = parse_env(&rich_validate_genui_card_json(
        valid_card.to_string(),
        false,
    ));
    assert_eq!(ok["ok"], true);
    assert_eq!(ok["data"]["cardId"], "card-1");

    let streaming_incomplete = parse_env(&rich_validate_genui_card_json(
        "{\"version\":1,\"cardId\":".to_owned(),
        true,
    ));
    assert_eq!(streaming_incomplete["ok"], false);
    assert_eq!(streaming_incomplete["error"]["incomplete"], true);

    let duplicate_key = parse_env(&rich_validate_genui_card_json(
        r#"{"version":1,"cardId":"a","cardId":"b","root":{"type":"text","id":"t1","text":"y"}}"#
            .to_owned(),
        false,
    ));
    assert_eq!(duplicate_key["ok"], false);
    assert_eq!(duplicate_key["error"]["code"], "duplicate_key");
    assert_eq!(duplicate_key["error"]["incomplete"], false);
}

#[test]
fn rich_build_live_html_document_supports_android_and_ios_isolated_modes_and_errors() {
    let android_opts = json!({
        "schemaVersion": 1,
        "mode": "live-html",
        "theme": {
            "mode": "dark",
            "fontScale": 1.1,
            "tokens": { "--color-foreground": "#ffffff" }
        },
        "bridgeNonce": "nonce-android-1",
        "fullscreen": false,
        "compact": true,
        "isFinal": true
    });
    let android_out = parse_env(&rich_build_live_html_document_json(
        "<div>Hello</div><iframe src=\"https://evil.example\"></iframe>".to_owned(),
        android_opts.to_string(),
    ));
    assert_eq!(android_out["ok"], true);
    let html = android_out["data"]["html"].as_str().expect("html string");
    assert!(html.contains("Hello"));
    assert!(!html.contains("<iframe"));
    assert!(html.contains("nonce-android-1"));
    assert!(android_out["data"]["isolatedBridgeScript"].is_null());

    // iOS isolated content-world mode keeps the secret nonce OUT of the page HTML.
    let ios_opts = json!({
        "mode": "live-html",
        "bridgeNonce": "nonce-ios-secret",
        "includeIsolatedBridgeScript": true
    });
    let ios_out = parse_env(&rich_build_live_html_document_json(
        "<p>Safe</p>".to_owned(),
        ios_opts.to_string(),
    ));
    assert_eq!(ios_out["ok"], true);
    let ios_html = ios_out["data"]["html"].as_str().expect("ios html");
    assert!(!ios_html.contains("nonce-ios-secret"));
    let isolated_script = ios_out["data"]["isolatedBridgeScript"]
        .as_str()
        .expect("isolated bridge script");
    assert!(isolated_script.contains("nonce-ios-secret"));

    // SVG mode stays script-free even if includeIsolatedBridgeScript and bridgeNonce are set.
    let svg_opts = json!({
        "mode": "svg",
        "bridgeNonce": "nonce-svg-ignored",
        "includeIsolatedBridgeScript": true
    });
    let svg_out = parse_env(&rich_build_live_html_document_json(
        "<svg><circle r=\"4\"/></svg>".to_owned(),
        svg_opts.to_string(),
    ));
    assert_eq!(svg_out["ok"], true);
    assert!(svg_out["data"]["isolatedBridgeScript"].is_null());
    assert!(
        svg_out["data"]["csp"]
            .as_str()
            .expect("csp")
            .contains("script-src 'none'")
    );
    assert!(
        !svg_out["data"]["html"]
            .as_str()
            .expect("svg html")
            .contains("nonce-svg-ignored")
    );

    let bad_opts = parse_env(&rich_build_live_html_document_json(
        "<p>x</p>".to_owned(),
        "{bad".to_owned(),
    ));
    assert_eq!(bad_opts["ok"], false);
    assert_eq!(bad_opts["error"]["code"], "invalid_json");
}

#[test]
fn rich_navigation_decision_and_parse_chart_round_trip() {
    let nav_allow = parse_env(&rich_navigation_decision_json(
        json!({
            "url": "about:blank",
            "isMainFrame": true
        })
        .to_string(),
    ));
    assert_eq!(nav_allow["ok"], true);
    assert_eq!(nav_allow["data"]["action"], "allow");

    let nav_ext = parse_env(&rich_navigation_decision_json(
        json!({
            "url": "https://docs.goat.si/guide",
            "isMainFrame": true,
            "isUserLinkActivated": true
        })
        .to_string(),
    ));
    assert_eq!(nav_ext["ok"], true);
    assert_eq!(nav_ext["data"]["action"], "open_external");
    assert_eq!(nav_ext["data"]["url"], "https://docs.goat.si/guide");

    let nav_block = parse_env(&rich_navigation_decision_json(
        json!({
            "url": "javascript:alert(1)",
            "isMainFrame": true,
            "isUserLinkActivated": true
        })
        .to_string(),
    ));
    assert_eq!(nav_block["ok"], true);
    assert_eq!(nav_block["data"]["action"], "block");

    let nav_bad = parse_env(&rich_navigation_decision_json(
        json!({ "schemaVersion": 2, "url": "about:blank" }).to_string(),
    ));
    assert_eq!(nav_bad["ok"], false);
    assert_eq!(nav_bad["error"]["code"], "unsupported_schema_version");

    let chart_ok = parse_env(&rich_parse_chart_json(
        json!({
            "type": "bar",
            "title": "Latency",
            "labels": ["A", "B"],
            "series": [{ "name": "p50", "values": [12, 24] }]
        })
        .to_string(),
        false,
    ));
    assert_eq!(chart_ok["ok"], true);
    assert_eq!(chart_ok["data"]["repaired"], false);
    assert_eq!(chart_ok["data"]["spec"]["chartType"], "bar");

    let chart_streaming = parse_env(&rich_parse_chart_json(
        r#"{"type":"line","labels":["Mon","Tue"],"series":[{"name":"QPS","values":[10,20"#
            .to_owned(),
        true,
    ));
    assert_eq!(chart_streaming["ok"], true);
    assert_eq!(chart_streaming["data"]["repaired"], true);

    let chart_err = parse_env(&rich_parse_chart_json("   ".to_owned(), false));
    assert_eq!(chart_err["ok"], false);
    assert_eq!(chart_err["error"]["code"], "invalid_chart_json");
}

fn live_html_env(fragment: &str, options: Value) -> Value {
    parse_env(&rich_build_live_html_document_json(
        fragment.to_owned(),
        options.to_string(),
    ))
}

/// A standalone page of about `target` bytes whose only `<script>` starts after 260 KiB.
fn standalone_page(target: usize) -> String {
    let head = "<!doctype html><html lang=\"ko\"><head><meta charset=\"utf-8\"><style>.scene{position:sticky;top:0}</style></head><body>";
    let tail = "<script>window.__scene=(1<<2)<10;/*end-of-author-script*/</script></body></html>";
    let row = "<p>시안 row</p>";
    let rows = (target - head.len() - tail.len()) / row.len();
    format!("{head}{}{tail}", row.repeat(rows))
}

#[test]
fn artifact_document_surface_keeps_a_320_kib_page_with_a_late_script_intact() {
    let page = standalone_page(320 * 1024);
    let script_at = page.find("<script>").expect("late script");
    assert!(script_at > 260 * 1024);
    let out = live_html_env(&page, json!({"surface": "artifact-document"}));
    assert_eq!(out["ok"], true, "{}", out["error"]);
    let html = out["data"]["html"].as_str().expect("html");
    assert!(html.contains(&page[script_at..]), "late script was cut");
    assert_eq!(
        html.matches("<p>시안 row</p>").count(),
        page.matches("<p>").count()
    );
}

#[test]
fn over_limit_html_returns_too_large_and_never_a_cut_document() {
    let mib = 1_048_576;
    // Every HTML artifact the host stores can be previewed.
    assert_eq!(mib as u64, goat2_contracts::ARTIFACT_MAX_TEXT_BYTES);
    for (len, options, max) in [
        (mib + 1, json!({"surface": "artifact-document"}), mib),
        (262_145, json!({"surface": "inline-fragment"}), 262_144),
        // Callers that send no surface keep the inline limit, streaming or final.
        (262_145, json!({"isFinal": false}), 262_144),
    ] {
        let out = live_html_env(&"x".repeat(len), options);
        assert_eq!(out["ok"], false);
        assert!(out["data"].is_null());
        assert_eq!(out["error"]["code"], "too_large");
        assert_eq!(out["error"]["exceededLimit"], true);
        assert_eq!(out["error"]["actualBytes"], len);
        assert_eq!(out["error"]["maxBytes"], max);
    }
    for (len, options) in [
        (mib, json!({"surface": "artifact-document"})),
        (262_144, json!({})),
    ] {
        let fragment = "x".repeat(len);
        let out = live_html_env(&fragment, options);
        assert_eq!(out["ok"], true);
        assert!(
            out["data"]["html"]
                .as_str()
                .expect("html")
                .contains(&fragment)
        );
    }
}

#[test]
fn artifact_document_css_is_full_bleed_and_scrolls_with_the_page() {
    for fullscreen in [false, true] {
        let out = live_html_env(
            "<main>x</main>",
            json!({"surface": "artifact-document", "fullscreen": fullscreen}),
        );
        let html = out["data"]["html"].as_str().expect("html");
        assert!(!html.contains("overflow-y:hidden"));
        assert!(!html.contains("overflow-x:hidden"));
        assert!(!html.contains("padding:16px"));
        assert!(!html.contains("goat-fullscreen"));
        assert!(html.contains("body{margin:0;padding:0}"));
        assert!(html.contains("overflow-y:visible"));
    }
    // Inline cards keep their own layout.
    let inline = live_html_env("<main>x</main>", json!({}));
    let inline = inline["data"]["html"].as_str().expect("html");
    assert!(inline.contains("#goat-viz-root{width:100%;min-width:0;overflow-y:hidden}"));
}

/// The iOS app loads the page as it is only when these hold (`LiveHtmlDocumentBuilder.corePage`).
#[test]
fn artifact_document_head_meets_the_native_loading_contract() {
    let page = "<!doctype html><html><head><script>author()</script></head><body>x</body></html>";
    for options in [
        json!({"surface": "artifact-document", "fullscreen": true}),
        json!({"surface": "artifact-document", "bridgeNonce": "nonce-1"}),
    ] {
        let out = live_html_env(page, options);
        let html = out["data"]["html"].as_str().expect("html");
        let at = |needle: &str| html.find(needle).unwrap_or_else(|| panic!("no {needle}"));
        let viewport = at(
            "<meta name=\"viewport\" content=\"width=device-width,initial-scale=1,viewport-fit=cover\">",
        );
        let policy =
            at("<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'");
        let lockdown = at("__goatSandboxEgressLocked");
        let first_script = at("<script");
        let first_script_end = at("</script>");
        let author = at("author()");
        assert!(viewport < author);
        assert!(policy < first_script);
        assert!(first_script < lockdown && lockdown < first_script_end);
        assert!(first_script_end < author);
        assert!(!html.contains("goat-theme"));
    }
}
