//! End-to-end UniFFI integration tests for Wave 20-R Lane R-20E + R-20F (`usage_omitted_ffi`).

use goat2_client_ffi::usage_omitted_ffi::{
    FfiDeferredTurnRange, FfiDeferredWorkReadPagePlanInput, FfiFileChangeInlineDiffStatus,
    FfiFleetHubUsageInput, FfiFleetLedgerStatus, FfiFleetUsageCollapseInput,
    FfiHydratedTurnItemStatus, FfiPairedNodeMapping, FfiParsedTurnItemKind,
    FfiPeerScopedUsageStatus, FfiScreenCellStatus, FfiScreenCellTargetKind,
    FfiToolOutputImageSource as Source, FfiToolOutputImageState as State, FfiTurnSeqAnchor,
    FfiUsageOmittedError, FfiUsagePeerCollapseScope, FfiUsagePeerLimitCard,
    deferred_merge_paginated_turn_lines_json, deferred_parse_folded_turn_ranges_json,
    deferred_plan_next_read_page, deferred_plan_read_page, deferred_resolve_turn_range,
    file_change_extract_file_patch, file_change_inline_diff_line_count,
    file_change_parse_inline_diff_json, omitted_is_summarized_input_json,
    omitted_parse_get_turn_item_response_json, omitted_parse_turn_item_summary_json,
    turn_diff_collect_stats_from_page_json, turn_diff_parse_stat_json,
    usage_aggregate_fleet_with_collapse, usage_collapse_limit_peers,
    usage_format_omitted_machines_notice, usage_parse_direct_machine_payload,
    usage_parse_omitted_machines_json, usage_parse_peer_scoped_payload,
    usage_parse_scoped_fleet_payload,
};
use serde_json::{Value, json};

fn sample_bucket(tokens: i64, cost: f64) -> Value {
    let agg = json!({
        "eventCount": 2,
        "inputTokens": tokens / 2,
        "cacheReadTokens": 0,
        "cacheWriteTokens": 0,
        "outputTokens": tokens / 2,
        "reasoningTokens": 0,
        "totalTokens": tokens,
        "estimatedCostUsd": cost,
        "effectiveCostUsd": cost,
        "pricedEventCount": 2,
        "unpricedEventCount": 0
    });
    json!({
        "totals": agg,
        "byProvider": [{ "provider": "claude", "aggregate": agg, "sessionCount": 1 }],
        "byModel": [{ "provider": "claude", "model": "claude-opus-4-6", "aggregate": agg }],
        "byDay": [{ "day": "2026-12-21", "provider": "claude", "aggregate": agg, "sessionCount": 1 }],
        "bySession": [{ "sessionId": "s1" }]
    })
}

#[test]
fn ffi_r20e_peer_collapse_omitted_machines_and_fleet_aggregation() {
    let peers: Vec<FfiUsagePeerLimitCard> = (1..=20)
        .map(|i| FfiUsagePeerLimitCard {
            node_id: format!("node-{i}"),
            name: format!("Machine {i}"),
            via_environment_id: "hub-env".to_owned(),
            online: i <= 12,
            stale: i > 12,
            has_limit_readings: i == 1,
        })
        .collect();

    let collapsed = usage_collapse_limit_peers(
        peers.clone(),
        FfiUsagePeerCollapseScope::AllEnvironments,
        Some("en_US".to_owned()),
    );
    assert_eq!(collapsed.visible_peers.len(), 1);
    assert_eq!(collapsed.collapsed_count, 19);
    assert_eq!(collapsed.collapsed_online_count, 11);
    assert_eq!(collapsed.collapsed_offline_count, 8);
    assert_eq!(collapsed.summary_en, "19 machines without limit readings");
    assert_eq!(collapsed.detail_en, "11 online · 8 offline");

    assert_eq!(
        usage_parse_omitted_machines_json(r#"{"omittedMachines":7}"#.to_owned()).unwrap(),
        7
    );
    assert!(matches!(
        usage_parse_omitted_machines_json(r#"{"omittedMachines":true}"#.to_owned()),
        Err(FfiUsageOmittedError::InvalidInput { .. })
    ));
    assert_eq!(
        usage_format_omitted_machines_notice(7, Some("ko_KR".to_owned())),
        "조회하지 않은 머신: 7대"
    );

    let bucket = sample_bucket(20_000, 1.25);
    let fleet_raw = json!({
        "usageLedger": { "today": bucket, "week7d": bucket, "month30d": bucket, "all": bucket },
        "usageLedgerScope": {
            "omittedMachines": 4,
            "machines": [
                { "machine": { "nodeId": "hub-node", "name": "Studio" }, "status": "reporting", "totals": { "week7d": bucket["totals"] } },
                { "machine": { "nodeId": "node-1", "name": "Mini" }, "status": "reporting", "totals": { "week7d": bucket["totals"] } }
            ]
        }
    })
    .to_string();

    let single = usage_parse_scoped_fleet_payload(
        "hub-env".to_owned(),
        "Studio".to_owned(),
        fleet_raw.clone(),
        "2026-12-16".to_owned(),
        "2026-12-22".to_owned(),
        1_766_365_200_000,
    )
    .unwrap();
    assert_eq!(single.status, FfiFleetLedgerStatus::Ready);
    assert_eq!(single.omitted_machines, 4);
    assert_eq!(single.machines.len(), 2);

    let peer_ok = usage_parse_peer_scoped_payload(
        "node-1".to_owned(),
        "Mini".to_owned(),
        fleet_raw.clone(),
        "2026-12-16".to_owned(),
        "2026-12-22".to_owned(),
        1_766_365_200_000,
    )
    .unwrap();
    assert_eq!(peer_ok.status, FfiPeerScopedUsageStatus::Ready);
    assert!(peer_ok.summary_json.is_some());

    let agg = usage_aggregate_fleet_with_collapse(FfiFleetUsageCollapseInput {
        hub_payloads: vec![FfiFleetHubUsageInput {
            hub_environment_id: "hub-env".to_owned(),
            hub_label: "Studio".to_owned(),
            raw_json: fleet_raw,
        }],
        paired_node_mappings: vec![FfiPairedNodeMapping {
            node_id: "hub-node".to_owned(),
            environment_id: "hub-env".to_owned(),
        }],
        peers,
        collapse_scope: FfiUsagePeerCollapseScope::AllEnvironments,
        since_day: "2026-12-16".to_owned(),
        until_day: "2026-12-22".to_owned(),
        now_epoch_ms: 1_766_365_200_000,
        locale_tag: Some("en".to_owned()),
    })
    .unwrap();
    assert_eq!(agg.fleet_ledger_status, FfiFleetLedgerStatus::Ready);
    assert_eq!(agg.omitted_machines, 4);
    assert_eq!(
        agg.omitted_notice_localized.as_deref(),
        Some("Machines not asked: 4")
    );
    assert_eq!(agg.totals.as_ref().map(|t| t.total_tokens), Some(20_000));
    assert_eq!(agg.machines[0].id, "hub-env");
    assert_eq!(agg.peer_collapse.collapsed_count, 19);
}

#[test]
fn ffi_r20f_deferred_work_omitted_hydration_turn_diff_stat_and_inline_diff() {
    let page = json!({
        "foldedTurns": [{ "runId": "run-7", "fromSeq": 20, "toSeq": 25, "omittedItems": 4 }],
        "lines": []
    })
    .to_string();
    let ranges = deferred_parse_folded_turn_ranges_json(page).unwrap();
    assert_eq!(ranges.len(), 1);

    let resolved = deferred_resolve_turn_range(
        ranges.clone(),
        vec![FfiTurnSeqAnchor {
            run_id: Some("run-7".to_owned()),
            seq: Some(26),
        }],
        "run-7:steer:1".to_owned(),
    )
    .expect("resolved range");
    assert_eq!(resolved.from_seq, 20);
    assert_eq!(resolved.to_seq, 25);

    let plan = deferred_plan_read_page(FfiDeferredWorkReadPagePlanInput {
        thread_id: "hub-1::goat2-remote:peer-mac:thr-99".to_owned(),
        machine_id: None,
        run_id: "run-7".to_owned(),
        from_seq: 20,
        to_seq: 25,
        transport_environment_id: None,
        remote_machine_node_id: None,
        remote_machine_name: Some("Mac Mini".to_owned()),
        max_limit: None,
    })
    .unwrap();
    assert_eq!(plan.before, 26);
    assert_eq!(plan.limit, 6);
    assert_eq!(plan.wire_thread_id, "thr-99");
    assert_eq!(plan.remote_machine_node_id.as_deref(), Some("peer-mac"));

    let cursor = deferred_plan_next_read_page(
        FfiDeferredTurnRange {
            run_id: "run-7".to_owned(),
            from_seq: 20,
            to_seq: 1000,
            omitted_items: 900,
            duration_ms: None,
            turn_index: None,
        },
        1001,
        Some(501),
        true,
        1,
        None,
        None,
    )
    .expect("next cursor");
    assert_eq!(cursor.before, 501);
    assert_eq!(cursor.limit, 481);

    let merged = deferred_merge_paginated_turn_lines_json(
        vec![
            r#"{"lines":[{"seq":24,"runId":"run-7","item":{"id":"b"}}]}"#.to_owned(),
            r#"{"lines":[{"seq":21,"runId":"run-7","item":{"id":"a"}}]}"#.to_owned(),
        ],
        Some(50),
        Some("run-7".to_owned()),
        Some(20),
        Some(25),
    )
    .unwrap();
    assert_eq!(merged.line_count, 2);
    assert_eq!(merged.oldest_seq, Some(21));
    assert_eq!(merged.newest_seq, Some(24));

    assert!(omitted_is_summarized_input_json(
        r#"{"truncated":true,"summary":"12 KB"}"#.to_owned()
    ));
    let summary = omitted_parse_turn_item_summary_json(
        r#"{"type":"dynamic_tool","id":"dt-1","toolName":"search","input":{"truncated":true,"summary":"query"},"outputOmitted":true}"#.to_owned(),
    )
    .unwrap();
    assert_eq!(summary.kind, FfiParsedTurnItemKind::DynamicTool);
    assert!(summary.needs_lazy_fetch);

    let detail = omitted_parse_get_turn_item_response_json(
        r#"{"turnItem":{"body":{"type":"command_execution","input":"cargo test","output":"ok","exitCode":0}}}"#.to_owned(),
        Some("command_execution".to_owned()),
    )
    .unwrap();
    assert_eq!(detail.status, FfiHydratedTurnItemStatus::Loaded);
    assert_eq!(detail.call_text.as_deref(), Some("cargo test"));
    assert_eq!(detail.output_text.as_deref(), Some("ok"));
    assert_eq!(detail.exit_code, Some(0));

    let stat = turn_diff_parse_stat_json(
        r#"{"type":"checkpoint","files":[{"path":"a.rs"}],"filesTotal":{"count":5,"additions":30,"deletions":4}}"#.to_owned(),
        Some("run-7".to_owned()),
    )
    .unwrap()
    .expect("stat");
    assert_eq!(stat.full_label, "\u{00b1} 5 files +30 \u{2212}4");

    let page_stats = turn_diff_collect_stats_from_page_json(
        r#"{"lines":[{"seq":1,"type":"item.completed","runId":"r1","item":{"type":"checkpoint","filesTotal":{"count":2,"additions":9,"deletions":3}}}]}"#.to_owned(),
    )
    .unwrap();
    assert_eq!(page_stats.len(), 1);
    assert_eq!(page_stats[0].file_count, 2);

    let patch = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,1 +1,2 @@\n line1\n+line2\n";
    assert_eq!(file_change_inline_diff_line_count(patch.to_owned()), 2);
    let extracted =
        file_change_extract_file_patch(patch.to_owned(), vec!["src/a.rs".to_owned()], None);
    assert!(extracted.matched);
    assert!(extracted.patch.contains("+line2"));
    let other = file_change_extract_file_patch(patch.to_owned(), vec!["src/b.rs".to_owned()], None);
    assert!(
        !other.matched,
        "another file's diff must not look like a match"
    );

    let diff_res = file_change_parse_inline_diff_json(
        json!({"type":"file_change","fileName":"src/a.rs","patch":patch}).to_string(),
        vec![],
        None,
        None,
        Some(400),
        false,
    )
    .unwrap();
    assert_eq!(diff_res.status, FfiFileChangeInlineDiffStatus::Loaded);
    assert_eq!(diff_res.hunk_line_count, 2);
    assert!(!diff_res.truncated);
}

#[test]
fn ffi_direct_machine_usage_is_ready_without_a_scope_and_relayed_usage_is_not() {
    let bucket = sample_bucket(9_000, 0.5);
    let reply = json!({
        "usageLedger": { "today": bucket, "week7d": bucket, "month30d": bucket, "all": bucket }
    })
    .to_string();
    let parse = |parser: fn(
        String,
        String,
        String,
        String,
        String,
        i64,
    ) -> Result<_, FfiUsageOmittedError>| {
        parser(
            "node-1".to_owned(),
            "Mini".to_owned(),
            reply.clone(),
            "2026-12-16".to_owned(),
            "2026-12-22".to_owned(),
            1_797_897_600_000,
        )
        .unwrap()
    };
    let direct = parse(usage_parse_direct_machine_payload);
    assert_eq!(direct.status, FfiPeerScopedUsageStatus::Ready);
    let summary: Value = serde_json::from_str(&direct.summary_json.expect("summary")).unwrap();
    assert_eq!(summary["totals"]["totalTokens"], 9_000);

    let relayed = parse(usage_parse_peer_scoped_payload);
    assert_eq!(relayed.status, FfiPeerScopedUsageStatus::Unsupported);
    assert!(relayed.summary_json.is_none());
}

#[test]
fn ffi_turn_detail_carries_the_screen_cell_and_native_summary_fields() {
    let item = json!({
        "type": "screen_cell", "title": "Check the invoice", "status": "completed",
        "cellStatus": "completed", "action": "open", "url": "https://goat.si/billing",
        "durationMs": 900, "engine": "chrome",
        "images": [{ "attachmentId": "shot-1", "mimeType": "image/png", "width": 10, "height": 20, "byteLen": 5 }],
        "receipts": [{ "action": "click", "target": "Pay", "verdict": "confirmed" }]
    });
    let detail = omitted_parse_get_turn_item_response_json(
        json!({ "turnItem": { "body": item } }).to_string(),
        None,
    )
    .unwrap();
    let cell = detail.screen_cell.expect("screen cell");
    assert_eq!(cell.title, "Check the invoice");
    assert_eq!(cell.status, FfiScreenCellStatus::Completed);
    assert_eq!(cell.target_label.as_deref(), Some("goat.si"));
    assert_eq!(cell.target_kind, Some(FfiScreenCellTargetKind::Site));
    assert_eq!(cell.activity_label.as_deref(), Some("Navigated"));
    assert_eq!(cell.duration_label.as_deref(), Some("900 ms"));
    assert_eq!(cell.engine_label.as_deref(), Some("Chrome"));
    assert_eq!(
        (cell.images[0].width, cell.images[0].byte_len),
        (10, Some(5))
    );
    assert_eq!(cell.receipts[0].status.as_deref(), Some("confirmed"));

    let summary = omitted_parse_turn_item_summary_json(item.to_string()).unwrap();
    assert_eq!(summary.screen_cell, Some(cell));
    assert_eq!(summary.status.as_deref(), Some("completed"));

    let search = omitted_parse_turn_item_summary_json(
        r#"{"type":"web_search","patterns":["a","b"],"results":[{"title":"T","url":"https://t.dev"}]}"#
            .to_owned(),
    )
    .unwrap();
    assert_eq!(search.search_patterns, vec!["a", "b"]);
    assert_eq!(search.full_output_text.as_deref(), Some("T\nhttps://t.dev"));
}

#[test]
fn ffi_work_item_images_come_in_one_list_with_their_source_and_state() {
    let line = json!({
        "type": "dynamic_tool", "status": "completed", "toolName": "view_image",
        "toolSummary": "/repo/a.png", "outputOmitted": true
    });
    let parsed = omitted_parse_turn_item_summary_json(line.to_string()).unwrap();
    let image = &parsed.output_images[0];
    assert_eq!(
        (image.source, image.state),
        (Source::ViewedFile, State::PendingFetch)
    );
    assert_eq!(image.viewed_image_path.as_deref(), Some("/repo/a.png"));

    let full = json!({ "turnItem": {
        "type": "dynamic_tool", "status": "completed", "toolName": "view_image",
        "toolSummary": "/repo/a.png",
        "output": [
            { "type": "image_omitted", "mimeType": "image/png",
              "reason": "viewed_image_path_present", "viewedImagePath": "/repo/a.png" },
            { "type": "image", "mimeType": "image/png", "attachmentId": "timg_1" },
            { "type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo=" }
        ]
    } });
    let detail = omitted_parse_get_turn_item_response_json(full.to_string(), None).unwrap();
    let sources: Vec<Source> = detail.images.iter().map(|image| image.source).collect();
    assert_eq!(
        sources,
        [Source::ViewedFile, Source::Attachment, Source::InlineBase64]
    );
    assert!(
        detail
            .images
            .iter()
            .all(|image| image.state == State::Loadable)
    );
    assert_eq!(detail.output_text, None);
}
