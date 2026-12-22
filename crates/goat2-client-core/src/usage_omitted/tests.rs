//! Unit tests for Wave 20-R Lane R-20E + R-20F (`goat2-client-core::usage_omitted`).

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::*;

fn sample_bucket(tokens: i64, cost: f64) -> Value {
    let agg = json!({
        "eventCount": 4,
        "inputTokens": tokens / 2,
        "cacheReadTokens": tokens / 4,
        "cacheWriteTokens": 0,
        "outputTokens": tokens / 4,
        "reasoningTokens": 0,
        "totalTokens": tokens,
        "cacheHitRate": 0.25,
        "estimatedCostUsd": cost,
        "effectiveCostUsd": cost,
        "pricedEventCount": 4,
        "unpricedEventCount": 0
    });
    json!({
        "totals": agg,
        "byProvider": [{ "provider": "codex", "aggregate": agg, "sessionCount": 2 }],
        "byModel": [{ "provider": "codex", "model": "gpt-6.1", "aggregate": agg }],
        "byDay": [{ "day": "2026-12-20", "provider": "codex", "aggregate": agg, "sessionCount": 2 }],
        "bySession": [{ "sessionId": "s1" }, { "sessionId": "s2" }]
    })
}

fn sample_fleet_payload(
    machines: Value,
    omitted_machines: Option<Value>,
    tokens: i64,
    cost: f64,
) -> String {
    let bucket = sample_bucket(tokens, cost);
    let mut scope = json!({ "machines": machines });
    if let Some(om) = omitted_machines {
        scope["omittedMachines"] = om;
    }
    json!({
        "usageLedger": {
            "generatedAt": "2026-12-22T01:00:00Z",
            "today": bucket,
            "week7d": bucket,
            "month30d": bucket,
            "all": bucket
        },
        "usageLedgerScope": scope
    })
    .to_string()
}

// ============================================================================
// R-20E Tests: Peer Collapse, omittedMachines & Disjoint Multi-Hub Aggregation
// ============================================================================

#[test]
fn peer_collapse_20_empty_and_2_active_peers_en_and_ko() {
    let peers: Vec<UsagePeerLimitCard> = (1..=20)
        .map(|i| UsagePeerLimitCard {
            node_id: format!("peer-{i}"),
            name: format!("Host {i}"),
            via_environment_id: "hub-1".to_owned(),
            online: i <= 15,
            stale: i > 15,
            has_limit_readings: i <= 2,
        })
        .collect();

    let res_en = collapse_usage_limit_peers(
        &peers,
        &UsagePeerCollapseScope::AllEnvironments,
        Some("en_US"),
    );
    assert_eq!(res_en.visible_peers.len(), 2);
    assert_eq!(res_en.visible_peers[0].node_id, "peer-1");
    assert_eq!(res_en.visible_peers[1].node_id, "peer-2");
    assert_eq!(res_en.collapsed_count, 18);
    assert_eq!(res_en.collapsed_online_count, 13);
    assert_eq!(res_en.collapsed_offline_count, 5);
    assert_eq!(res_en.summary_en, "18 machines without limit readings");
    assert_eq!(res_en.detail_en, "13 online · 5 offline");
    assert_eq!(res_en.summary_localized, res_en.summary_en);
    assert_eq!(res_en.detail_localized, res_en.detail_en);

    let res_ko = collapse_usage_limit_peers(
        &peers,
        &UsagePeerCollapseScope::AllEnvironments,
        Some("ko_KR"),
    );
    assert_eq!(res_ko.summary_ko, "한도 정보 없는 머신 18대");
    assert_eq!(res_ko.detail_ko, "온라인 13 · 오프라인 5");
    assert_eq!(res_ko.summary_localized, res_ko.summary_ko);
    assert_eq!(res_ko.detail_localized, res_ko.detail_ko);

    // Single-peer selection keeps empty peer visible with explicit label (iOS B19 & Android .18).
    let single_online = collapse_usage_limit_peers(
        &peers,
        &UsagePeerCollapseScope::SinglePeer {
            node_id: "peer-3".to_owned(),
        },
        Some("en_US"),
    );
    assert_eq!(single_online.visible_peers.len(), 1);
    assert_eq!(single_online.collapsed_count, 0);
    assert_eq!(
        single_online.single_peer_empty_label.as_deref(),
        Some("No reading")
    );

    let single_offline_ko = collapse_usage_limit_peers(
        &peers,
        &UsagePeerCollapseScope::SinglePeer {
            node_id: "peer-20".to_owned(),
        },
        Some("ko"),
    );
    assert_eq!(
        single_offline_ko.single_peer_empty_label.as_deref(),
        Some("오프라인")
    );

    // Explicit paired-environment filter hides fleet peers completely.
    let selected = collapse_usage_limit_peers(
        &peers,
        &UsagePeerCollapseScope::SelectedEnvironments,
        Some("en"),
    );
    assert!(selected.visible_peers.is_empty());
    assert!(selected.collapsed_empty_peers.is_empty());
}

#[test]
fn peer_collapse_singular_all_online_all_offline_and_dedup() {
    let one_online = vec![
        UsagePeerLimitCard {
            node_id: "p1".to_owned(),
            name: "Mini".to_owned(),
            via_environment_id: "hub".to_owned(),
            online: false,
            stale: true,
            has_limit_readings: false,
        },
        // Duplicate node_id with online=true wins cleanly.
        UsagePeerLimitCard {
            node_id: "p1".to_owned(),
            name: "Mini".to_owned(),
            via_environment_id: "hub".to_owned(),
            online: true,
            stale: false,
            has_limit_readings: false,
        },
    ];
    let res = collapse_usage_limit_peers(
        &one_online,
        &UsagePeerCollapseScope::AllEnvironments,
        Some("en"),
    );
    assert_eq!(res.collapsed_count, 1);
    assert_eq!(res.summary_en, "1 machine without limit readings");
    assert_eq!(res.detail_en, "No reading");
    assert_eq!(res.detail_ko, "측정값 없음");

    let one_offline = vec![UsagePeerLimitCard {
        node_id: "p2".to_owned(),
        name: "".to_owned(),
        via_environment_id: "hub".to_owned(),
        online: false,
        stale: true,
        has_limit_readings: false,
    }];
    let res_off = collapse_usage_limit_peers(
        &one_offline,
        &UsagePeerCollapseScope::AllEnvironments,
        Some("ko_KR"),
    );
    assert_eq!(res_off.collapsed_empty_peers[0].name, "p2");
    assert_eq!(res_off.detail_en, "Offline");
    assert_eq!(res_off.detail_ko, "오프라인");
}

#[test]
fn omitted_machines_validation_and_notices() {
    assert_eq!(parse_omitted_machines_from_scope_json("{}").unwrap(), 0);
    assert_eq!(
        parse_omitted_machines_from_scope_json(r#"{"omittedMachines":null}"#).unwrap(),
        0
    );
    assert_eq!(
        parse_omitted_machines_from_scope_json(r#"{"omittedMachines":0}"#).unwrap(),
        0
    );
    assert_eq!(
        parse_omitted_machines_from_scope_json(r#"{"omittedMachines":7}"#).unwrap(),
        7
    );
    assert!(parse_omitted_machines_from_scope_json(r#"{"omittedMachines":-1}"#).is_err());
    assert!(parse_omitted_machines_from_scope_json(r#"{"omittedMachines":true}"#).is_err());
    assert!(parse_omitted_machines_from_scope_json(r#"{"omittedMachines":false}"#).is_err());
    assert!(parse_omitted_machines_from_scope_json(r#"{"omittedMachines":1.5}"#).is_err());
    assert!(parse_omitted_machines_from_scope_json(r#"{"omittedMachines":"7"}"#).is_err());

    assert_eq!(
        format_omitted_machines_notice(7, Some("en_US")),
        "Machines not asked: 7"
    );
    assert_eq!(
        format_omitted_machines_notice(1_250, Some("ko_KR")),
        "조회하지 않은 머신: 1,250대"
    );
}

#[test]
fn fleet_aggregation_dedups_overlapping_hubs_and_sums_disjoint_meshes() {
    let totals_week = sample_bucket(12_000, 0.42)["totals"].clone();
    // Hub A reports {hub-node-a, peer-1}, omittedMachines = 3.
    let hub_a = sample_fleet_payload(
        json!([
            { "machine": { "nodeId": "hub-node-a", "name": "Hub A" }, "status": "reporting", "totals": { "week7d": totals_week } },
            { "machine": { "nodeId": "peer-1", "name": "Peer 1" }, "status": "reporting", "totals": { "week7d": totals_week } },
            { "machine": { "nodeId": "peer-old", "name": "Old Box" }, "status": "unsupported" }
        ]),
        Some(json!(3)),
        12_000,
        0.42,
    );
    // Hub B overlaps on peer-1 (must NOT double-count totals, omittedMachines takes max(3, 5) = 5).
    let hub_b_overlapping = sample_fleet_payload(
        json!([
            { "machine": { "nodeId": "peer-1", "name": "Peer 1" }, "status": "reporting", "totals": { "week7d": totals_week } },
            { "machine": { "nodeId": "peer-off", "name": "Sleepy" }, "status": "unreachable" }
        ]),
        Some(json!(5)),
        12_000,
        0.42,
    );
    // Hub C is a completely disjoint mesh {hub-node-c} with 8,000 tokens & omittedMachines = 2.
    let hub_c_disjoint = sample_fleet_payload(
        json!([
            { "machine": { "nodeId": "hub-node-c", "name": "Hub C" }, "status": "reporting", "totals": { "week7d": sample_bucket(8_000, 0.28)["totals"] } }
        ]),
        Some(json!(2)),
        8_000,
        0.28,
    );

    let mut paired = BTreeMap::new();
    paired.insert("hub-node-a".to_owned(), "env-a".to_owned());

    let result = aggregate_fleet_usage_with_collapse(&FleetUsageCollapseInput {
        hub_payloads: vec![
            FleetHubUsageInput {
                hub_environment_id: "env-b".to_owned(),
                hub_label: "Hub B".to_owned(),
                raw_json: hub_b_overlapping,
            },
            FleetHubUsageInput {
                hub_environment_id: "env-a".to_owned(),
                hub_label: "Hub A".to_owned(),
                raw_json: hub_a,
            },
            FleetHubUsageInput {
                hub_environment_id: "env-c".to_owned(),
                hub_label: "Hub C".to_owned(),
                raw_json: hub_c_disjoint,
            },
        ],
        paired_node_to_env: paired,
        peers: vec![
            UsagePeerLimitCard {
                node_id: "peer-1".to_owned(),
                name: "Peer 1".to_owned(),
                via_environment_id: "env-a".to_owned(),
                online: true,
                stale: false,
                has_limit_readings: true,
            },
            UsagePeerLimitCard {
                node_id: "peer-off".to_owned(),
                name: "Sleepy".to_owned(),
                via_environment_id: "env-b".to_owned(),
                online: false,
                stale: true,
                has_limit_readings: false,
            },
        ],
        collapse_scope: UsagePeerCollapseScope::AllEnvironments,
        since_day: "2026-12-16".to_owned(),
        until_day: "2026-12-22".to_owned(),
        now_epoch_ms: 1_766_365_200_000,
        locale_tag: Some("ko_KR".to_owned()),
    })
    .unwrap();

    assert_eq!(result.fleet_ledger_status, FleetLedgerStatus::Ready);
    // Hub A (12k) + Hub C (8k) = 20k; Hub B overlapped on peer-1 so NOT double-counted!
    let totals = result.totals.expect("fleet totals");
    assert_eq!(totals.total_tokens, 20_000);
    assert!((totals.cost_usd - 0.70).abs() < 1e-6);
    // Sorted order: Hub A (2 reporting, om=3), Hub B (1 reporting, overlaps -> max(3,5)=5), Hub C (1 reporting, disjoint -> 5+2=7).
    assert_eq!(result.omitted_machines, 7);
    assert_eq!(
        result.omitted_notice_en.as_deref(),
        Some("Machines not asked: 7")
    );
    assert_eq!(
        result.omitted_notice_ko.as_deref(),
        Some("조회하지 않은 머신: 7대")
    );
    // hub-node-a normalized to env-a (P1-3).
    assert!(result.machines.iter().any(|m| m.id == "env-a"));
    assert_eq!(result.reporting_machine_count, 3);
    assert_eq!(result.unsupported_machine_count, 1);
    assert_eq!(result.unreachable_machine_count, 1);
    assert_eq!(result.peer_collapse.visible_peers.len(), 1);
    assert_eq!(result.peer_collapse.collapsed_count, 1);
}

#[test]
fn legacy_host_without_scope_reports_unsupported_and_peer_non_reporting_refuses_ledger() {
    let bucket = sample_bucket(5_000, 0.15);
    let legacy = json!({
        "usageLedger": { "today": bucket, "week7d": bucket, "month30d": bucket, "all": bucket }
    })
    .to_string();
    let parsed = parse_scoped_fleet_usage_payload(
        "hub-old",
        "Legacy Hub",
        &legacy,
        "2026-12-16",
        "2026-12-22",
        1_766_365_200_000,
    )
    .unwrap();
    assert_eq!(parsed.status, FleetLedgerStatus::Unsupported);
    assert!(parsed.summary.is_none());

    // P0-5: Single-peer query returning status=unreachable must never produce a Ready zeroed ledger.
    let unreachable_peer = sample_fleet_payload(
        json!([{ "machine": { "nodeId": "peer-z", "name": "Sleepy Mini" }, "status": "unreachable" }]),
        Some(json!(0)),
        0,
        0.0,
    );
    let peer_res = parse_peer_scoped_usage_payload(
        "peer-z",
        "Sleepy Mini",
        &unreachable_peer,
        "2026-12-16",
        "2026-12-22",
        1_766_365_200_000,
    )
    .unwrap();
    assert_eq!(peer_res.status, PeerScopedUsageStatus::Unreachable);
    assert!(peer_res.summary.is_none());
}

// ============================================================================
// R-20F Tests: Deferred-Work Planner, Chronological Merge, Omitted Items,
// TurnDiffStat, and 400-Line Bounded Inline Diff
// ============================================================================

#[test]
fn deferred_work_range_planning_remote_routing_and_multipage_cursor() {
    let page = json!({
        "foldedTurns": [{
            "turnIndex": 0,
            "runId": "run-def-1",
            "fromSeq": 11,
            "toSeq": 15,
            "omittedItems": 3,
            "durationMs": 4200
        }],
        "lines": []
    })
    .to_string();
    let ranges = parse_folded_turn_ranges_json(&page).unwrap();
    assert_eq!(ranges.len(), 1);
    assert_eq!(ranges[0].from_seq, 11);
    assert_eq!(ranges[0].to_seq, 15);

    // `:steer:` run ID matches base folded range.
    let resolved = resolve_deferred_turn_range(&ranges, &[], "run-def-1:steer:2").unwrap();
    assert_eq!(resolved.from_seq, 11);
    assert_eq!(resolved.to_seq, 15);

    // Plan read_page with goat2-remote prefix and sanitized machine name.
    let plan = plan_deferred_work_read_page(&DeferredWorkReadPagePlanInput {
        thread_id: "hub-studio::goat2-remote:peer%2Dmac:thr-def-1".to_owned(),
        machine_id: None,
        run_id: "run-def-1".to_owned(),
        from_seq: 11,
        to_seq: 15,
        transport_environment_id: None,
        remote_machine_node_id: None,
        remote_machine_name: Some("MacBook\u{2028}Peer\n".to_owned()),
        max_limit: None,
    })
    .unwrap();
    assert_eq!(plan.method, "read_page");
    assert_eq!(plan.transport_environment_id.as_deref(), Some("hub-studio"));
    assert_eq!(plan.wire_thread_id, "thr-def-1");
    assert_eq!(plan.before, 16);
    assert_eq!(plan.limit, 5);
    assert_eq!(plan.remote_machine_node_id.as_deref(), Some("peer-mac"));
    assert_eq!(plan.remote_machine_name.as_deref(), Some("MacBookPeer"));
    assert!(!plan.has_more_pages_possible);
    let params: Value = serde_json::from_str(&plan.params_json).unwrap();
    assert_eq!(params["threadId"], "thr-def-1");
    assert_eq!(params["before"], 16);
    assert_eq!(params["limit"], 5);
    assert_eq!(params["machine"]["nodeId"], "peer-mac");
    assert_eq!(params["machine"]["name"], "MacBookPeer");

    // Multi-page backward cursor stops at from_seq or page cap.
    let big_range = DeferredTurnRange {
        run_id: "run-big".to_owned(),
        from_seq: 10,
        to_seq: 1200,
        omitted_items: 900,
        duration_ms: None,
        turn_index: None,
    };
    let next = plan_next_deferred_work_page(&big_range, 1201, Some(701), true, 1, None, None)
        .expect("second page cursor");
    assert_eq!(next.before, 701);
    assert_eq!(next.limit, 500);
    assert_eq!(next.next_page_index, 2);
    // Exhausted page budget returns None.
    assert!(
        plan_next_deferred_work_page(&big_range, 701, Some(201), true, 4, None, None).is_none()
    );
    // Reached from_seq returns None.
    assert!(plan_next_deferred_work_page(&big_range, 201, Some(10), true, 2, None, None).is_none());
}

#[test]
fn merge_paginated_turn_lines_orders_chronologically_and_deduplicates() {
    let page_newer = json!({
        "lines": [
            { "seq": 14, "type": "item.completed", "runId": "run-multi", "item": { "id": "cmd-late", "type": "command_execution", "input": "step-2" } },
            { "seq": 15, "type": "item.completed", "runId": "run-other", "item": { "id": "other", "type": "command_execution", "input": "ignore" } }
        ]
    })
    .to_string();
    let page_older = json!({
        "lines": [
            { "seq": 11, "type": "item.completed", "runId": "run-multi", "item": { "id": "cmd-early", "type": "command_execution", "input": "step-1" } },
            { "seq": 14, "type": "item.completed", "runId": "run-multi", "item": { "id": "cmd-late", "type": "command_execution", "input": "step-2-updated" } }
        ]
    })
    .to_string();

    let merged = merge_paginated_turn_lines_json(
        &[page_newer, page_older],
        Some(100),
        Some("run-multi"),
        Some(11),
        Some(15),
    )
    .unwrap();
    assert_eq!(merged.line_count, 2);
    assert_eq!(merged.oldest_seq, Some(11));
    assert_eq!(merged.newest_seq, Some(14));
    let arr: Vec<Value> = serde_json::from_str(&merged.merged_lines_json).unwrap();
    assert_eq!(arr[0]["item"]["id"], "cmd-early");
    assert_eq!(arr[1]["item"]["id"], "cmd-late");
    assert_eq!(arr[1]["item"]["input"], "step-2-updated");
}

#[test]
fn parse_omitted_command_dynamic_tool_search_and_get_turn_item() {
    let cmd = parse_turn_item_summary_json(
        r#"{"type":"command_execution","id":"cmd-1","input":"","outputOmitted":true,"exitCode":0}"#,
    )
    .unwrap();
    assert_eq!(cmd.kind, ParsedTurnItemKind::CommandExecution);
    assert!(cmd.output_omitted);
    assert!(cmd.needs_lazy_fetch);
    assert!(cmd.can_expand);

    assert!(is_summarized_input_json(
        r#"{"truncated":true,"summary":"3 files (12 KB)"}"#
    ));
    assert!(!is_summarized_input_json(
        r#"{"truncated":false,"summary":"nope"}"#
    ));

    let dyn_item = parse_turn_item_summary_json(
        r#"{"type":"dynamic_tool","id":"dt-1","toolName":"mcp__docs__fetch","input":{"truncated":true,"summary":"3 files (12 KB)"},"outputOmitted":true,"toolSummary":"Fetched 3 docs"}"#,
    )
    .unwrap();
    assert!(dyn_item.output_omitted);
    assert!(dyn_item.input_summarized);
    assert!(dyn_item.needs_lazy_fetch);
    assert_eq!(dyn_item.call_text.as_deref(), Some("3 files (12 KB)"));
    assert_eq!(dyn_item.output_text.as_deref(), Some("Fetched 3 docs"));

    // Web search results + links.
    let ws = parse_turn_item_summary_json(
        r#"{"type":"web_search","id":"ws-1","patterns":["rust","uniffi"],"results":[{"title":"Swift Concurrency","url":"https://swift.org/concurrency","snippet":"Guide."},{"url":"https://example.com/only","snippet":"Fallback."}]}"#,
    )
    .unwrap();
    assert_eq!(ws.search_query.as_deref(), Some("rust, uniffi"));
    assert_eq!(ws.search_results.len(), 2);
    assert_eq!(ws.output_links.len(), 2);
    assert_eq!(
        ws.output_text.as_deref(),
        Some(
            "Swift Concurrency\nhttps://swift.org/concurrency\nGuide.\n\nhttps://example.com/only\nFallback."
        )
    );

    // File search grouped matches vs plain filename list.
    let fs = parse_turn_item_summary_json(
        r#"{"type":"file_search","id":"fs-1","results":[{"fileName":"A.rs","line":12,"column":5,"preview":"let x = 1;  "},{"fileName":"A.rs","line":20,"preview":"x"},{"fileName":"B.rs","line":3,"preview":"use std;"}]}"#,
    )
    .unwrap();
    assert_eq!(
        fs.output_text.as_deref(),
        Some("A.rs\n12:5: let x = 1;\n20: x\n\nB.rs\n3: use std;")
    );

    // get_turn_item preserves 0/1/bool/empty string, raster PNG, and rejects SVG + JSON literals.
    let hydrated = parse_get_turn_item_response_json(
        r#"{"turnItem":{"body":{"type":"dynamic_tool","input":{"offset":0,"limit":1,"dryRun":false,"verbose":true,"prefix":""},"output":{"content":[{"type":"text","text":"Done."},{"type":"image","mimeType":"image/png","data":"iVBORw=="},{"type":"image","mimeType":"image/svg+xml","data":"PHN2Zz4="},{"type":"resource_link","uri":"https://goat.si/doc","title":"Doc"}]}}}}"#,
        Some("dynamic_tool"),
    )
    .unwrap();
    assert_eq!(hydrated.status, HydratedTurnItemStatus::Loaded);
    assert_eq!(
        hydrated.call_text.as_deref(),
        Some("dryRun false\nlimit 1\noffset 0\nprefix \"\"\nverbose true")
    );
    assert_eq!(hydrated.output_text.as_deref(), Some("Done."));
    assert_eq!(hydrated.images.len(), 1);
    assert_eq!(hydrated.images[0].mime_type, "image/png");
    assert_eq!(hydrated.links.len(), 1);
    assert_eq!(hydrated.links[0].uri, "https://goat.si/doc");

    let empty_lit = parse_get_turn_item_response_json("null", None).unwrap();
    assert_eq!(empty_lit.status, HydratedTurnItemStatus::Empty);
}

#[test]
fn turn_diff_stat_uses_files_total_count_and_collects_per_run() {
    let checkpoint = r#"{
        "type": "checkpoint",
        "files": [{"path": "A.kt", "additions": 1, "deletions": 0}],
        "filesTotal": {"count": 7, "additions": 42, "deletions": 9},
        "turnCount": 2
    }"#;
    let stat = parse_turn_diff_stat_json(checkpoint, Some("run-chk-1"))
        .unwrap()
        .expect("diff stat");
    assert_eq!(stat.run_id.as_deref(), Some("run-chk-1"));
    assert_eq!(stat.file_count, 7);
    assert_eq!(stat.additions, 42);
    assert_eq!(stat.deletions, 9);
    assert_eq!(stat.turn_count, Some(2));
    assert_eq!(stat.files_label, "7 files");
    assert_eq!(stat.compact_label, "+42 \u{2212}9");
    assert_eq!(stat.full_label, "\u{00b1} 7 files +42 \u{2212}9");
    assert_eq!(
        stat.accessibility_label,
        "Review 7 files changed, 42 additions, 9 deletions"
    );

    let page = json!({
        "lines": [
            { "seq": 1, "type": "run.started", "runId": "run-a" },
            { "seq": 2, "type": "item.completed", "item": { "type": "checkpoint", "files": [{"path": "One.rs", "additions": 3, "deletions": 1}] } },
            { "seq": 3, "type": "run.finished", "runId": "run-a" }
        ]
    })
    .to_string();
    let collected = collect_turn_diff_stats_from_page_json(&page).unwrap();
    assert_eq!(collected.len(), 1);
    assert_eq!(collected[0].run_id.as_deref(), Some("run-a"));
    assert_eq!(collected[0].full_label, "\u{00b1} 1 file +3 \u{2212}1");
}

#[test]
fn file_change_inline_diff_respects_patch_omitted_git_quotes_and_400_line_cap() {
    // patchOmitted skips diffStr on log-line parse so expansion triggers get_turn_item.
    let omitted = parse_file_change_inline_diff_json(
        r#"{"type":"file_change","fileName":"src/lib.rs","patchOmitted":true,"diffStr":"stale preview","additions":10,"deletions":2}"#,
        &[],
        None,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(
        omitted.status,
        FileChangeInlineDiffStatus::OmittedNeedsFetch
    );
    assert!(omitted.patch_omitted);
    assert!(omitted.patch.is_none());

    // Multi-file patch with Korean git-quoted path (\355\225\234.rs = 한.rs) + trailing blank context line.
    let multi_patch = concat!(
        "diff --git a/src/other.rs b/src/other.rs\n",
        "--- a/src/other.rs\n",
        "+++ b/src/other.rs\n",
        "@@ -1,1 +1,1 @@\n",
        "-old\n",
        "+new\n",
        "diff --git \"a/src/\\355\\225\\234.rs\" \"b/src/\\355\\225\\234.rs\"\n",
        "--- \"a/src/\\355\\225\\234.rs\"\n",
        "+++ \"b/src/\\355\\225\\234.rs\"\n",
        "@@ -1,2 +1,2 @@\n",
        "-hello\n",
        "+world\n",
        " \n"
    );
    let extraction =
        extract_file_patch(multi_patch, &["/repo/src/한.rs".to_owned()], Some("/repo"));
    assert!(extraction.matched);
    let extracted = extraction.patch;
    assert!(extracted.contains("+world"));
    assert!(!extracted.contains("src/other.rs"));
    assert!(
        extracted.ends_with("\n "),
        "trailing blank context line must be preserved: {extracted:?}"
    );

    // 450-line hunk caps rendered_lines to 400 and flags truncated + exceeds_inline_limit.
    let mut big = String::from(
        "diff --git a/src/big.rs b/src/big.rs\n--- a/src/big.rs\n+++ b/src/big.rs\n@@ -1,1 +1,450 @@\n",
    );
    for i in 0..450 {
        big.push_str(&format!("+line_{i}\n"));
    }
    let reply = json!({ "turnItem": { "body": { "fileName": "/work/src/big.rs", "patch": big } } })
        .to_string();
    let res =
        parse_file_change_inline_diff_json(&reply, &[], None, Some("/work"), None, true).unwrap();
    assert_eq!(res.status, FileChangeInlineDiffStatus::Loaded);
    assert_eq!(res.display_path, "src/big.rs");
    assert_eq!(res.hunk_line_count, 450);
    assert_eq!(res.rendered_lines.len(), 400);
    assert!(res.truncated);
    assert!(res.exceeds_inline_limit);

    // Failed file_change carries failure_detail and never sets patch_omitted.
    let failed = parse_file_change_inline_diff_json(
        r#"{"type":"file_change","fileName":"src/fail.rs","status":"failed","diffStr":"permission denied"}"#,
        &[],
        None,
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(failed.status, FileChangeInlineDiffStatus::Failed);
    assert_eq!(failed.failure_detail.as_deref(), Some("permission denied"));
    assert!(!failed.patch_omitted);
}

#[test]
fn cgate_r1_regressions_mcp_content_base64_changes_filter_run_boundaries_and_meta() {
    // P1-1a: Image-only MCP `content` wrapper must NOT dump raw base64 JSON into `output_text`.
    let img_only = parse_get_turn_item_response_json(
        r#"{"turnItem":{"body":{"type":"dynamic_tool","output":{"content":[{"type":"image","mimeType":"image/png","data":"iVBORw0KGgo="}]}}}}"#,
        Some("dynamic_tool"),
    )
    .unwrap();
    assert_eq!(img_only.status, HydratedTurnItemStatus::Loaded);
    assert_eq!(img_only.images.len(), 1);
    assert_eq!(
        img_only.output_text, None,
        "image-only MCP wrapper must not dump base64 JSON into output_text"
    );

    // P1-1b: Non-MCP object with a `content` key alongside sibling fields preserves all fields.
    let non_mcp = parse_get_turn_item_response_json(
        r#"{"turnItem":{"body":{"type":"dynamic_tool","output":{"path":"a.rs","content":"fn main(){}","lineCount":1}}}}"#,
        Some("dynamic_tool"),
    )
    .unwrap();
    let non_mcp_out = non_mcp.output_text.expect("non-MCP JSON preserved");
    assert!(non_mcp_out.contains("a.rs"));
    assert!(non_mcp_out.contains("lineCount"));

    // P1-2: Invalid base64 & missing source.type=="base64" must be rejected.
    let bad_imgs = parse_get_turn_item_response_json(
        r#"{"turnItem":{"body":{"type":"dynamic_tool","output":{"content":[{"type":"image","mimeType":"image/png","data":"not-base64!!!"},{"type":"image","mimeType":"image/png","data":"===="},{"type":"image","source":{"media_type":"image/png","data":"iVBORw0KGgo="}},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgo="}}]}}}}"#,
        Some("dynamic_tool"),
    )
    .unwrap();
    assert_eq!(
        bad_imgs.images.len(),
        1,
        "only the valid base64 image with explicit source.type=base64 must pass"
    );

    // P1-3: `changes[].diff` filters by target_paths even when entries are hunk-only diffs.
    let changes_item = json!({
        "type": "file_change",
        "changes": [
            { "path": "src/a.rs", "diff": "@@ -1,1 +1,1 @@\n-oldA\n+newA\n" },
            { "path": "src/b.rs", "diff": "@@ -1,1 +1,1 @@\n-oldB\n+newB\n" }
        ]
    })
    .to_string();
    let filtered_diff = parse_file_change_inline_diff_json(
        &changes_item,
        &["/work/src/b.rs".to_owned()],
        None,
        Some("/work"),
        None,
        false,
    )
    .unwrap();
    assert_eq!(filtered_diff.status, FileChangeInlineDiffStatus::Loaded);
    let patch = filtered_diff.patch.expect("matched b.rs diff");
    assert!(patch.contains("+newB"));
    assert!(!patch.contains("+newA"));

    // P2-4: Reject path-traversal/unsafe attachment IDs and deduplicate duplicates.
    let screen_item = parse_turn_item_summary_json(
        r#"{"type":"screen_cell","id":"sc-1","images":[{"attachmentId":"att-1","mimeType":"image/png"},{"attachmentId":"att-1","mimeType":"image/png"},{"attachmentId":"../escape","mimeType":"image/png"},{"attachmentId":"bad?query=1","mimeType":"image/png"}]}"#,
    )
    .unwrap();
    assert_eq!(screen_item.output_images.len(), 1);
    assert_eq!(
        screen_item.output_images[0].attachment_id.as_deref(),
        Some("att-1")
    );

    // P2-5: `merge_paginated_turn_lines_json` tracks active run boundaries so runId-less lines
    // belonging to `run-other` never leak into `run-target`.
    let mixed_page = json!({
        "lines": [
            { "seq": 1, "type": "run.started", "runId": "run-other" },
            { "seq": 2, "type": "item.completed", "item": { "id": "other-item", "type": "command_execution" } },
            { "seq": 3, "type": "run.finished", "runId": "run-other" },
            { "seq": 4, "type": "run.started", "runId": "run-target" },
            { "seq": 5, "type": "item.completed", "item": { "id": "target-item", "type": "command_execution" } },
            { "seq": 6, "type": "run.finished", "runId": "run-target" }
        ]
    })
    .to_string();
    let merged =
        merge_paginated_turn_lines_json(&[mixed_page], Some(50), Some("run-target"), None, None)
            .unwrap();
    let lines: Vec<Value> = serde_json::from_str(&merged.merged_lines_json).unwrap();
    let seqs: Vec<u64> = lines
        .iter()
        .filter_map(|v| v.get("seq").and_then(Value::as_u64))
        .collect();
    assert_eq!(seqs, vec![4, 5, 6]);

    // P2-6: Direct `{"value": {...}}` envelope and JSON string literal on fetched file_change.
    let direct_val = parse_get_turn_item_response_json(
        r#"{"value":{"type":"command_execution","input":"pwd","output":"/tmp","exitCode":0}}"#,
        None,
    )
    .unwrap();
    assert_eq!(direct_val.status, HydratedTurnItemStatus::Loaded);
    assert_eq!(direct_val.output_text.as_deref(), Some("/tmp"));

    let json_str_diff = parse_file_change_inline_diff_json(
        r#""diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1 +1 @@\n-a\n+b\n""#,
        &["x.rs".to_owned()],
        None,
        None,
        None,
        true,
    )
    .unwrap();
    assert_eq!(json_str_diff.status, FileChangeInlineDiffStatus::Loaded);
    assert!(json_str_diff.patch.unwrap().contains("+b"));

    // P2-7: `compact_output_meta_summary` supports `artifact.title` and `goatMcpApp.tool`/`mcpApp.tool`.
    let art_tool = parse_turn_item_summary_json(
        r#"{"type":"dynamic_tool","id":"dt-art","toolName":"artifact.create","outputOmitted":true,"outputMeta":{"artifact":{"artifactId":"a1","title":"Design Spec"}}}"#,
    )
    .unwrap();
    assert_eq!(art_tool.output_text.as_deref(), Some("Design Spec"));

    let mcp_tool = parse_turn_item_summary_json(
        r#"{"type":"dynamic_tool","id":"dt-mcp","toolName":"mcp","outputOmitted":true,"outputMeta":{"goatMcpApp":{"attachmentId":"att-9","tool":"Chart Viewer"}}}"#,
    )
    .unwrap();
    assert_eq!(mcp_tool.output_text.as_deref(), Some("Chart Viewer"));
}
