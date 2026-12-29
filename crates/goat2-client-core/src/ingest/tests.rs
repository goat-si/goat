use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{
    ALL_HOST_FRAME_ROUTE_KINDS, HostFrameDomain, HostFrameParseError, HostFrameRouteKind,
    infer_provider_driver_from_instance_id, infer_provider_driver_from_model,
    parse_and_route_host_frame, parse_card_metadata_json, resolve_display_provider_driver,
};

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates")
        .parent()
        .expect("root")
        .to_path_buf()
}

#[test]
fn all_90_route_kinds_have_unique_snake_case_wire_types() {
    assert_eq!(ALL_HOST_FRAME_ROUTE_KINDS.len(), 92);
    let mut seen = BTreeSet::new();
    for kind in ALL_HOST_FRAME_ROUTE_KINDS {
        let wire = kind.wire_type();
        assert!(!wire.is_empty(), "empty wire type for {kind:?}");
        assert!(
            wire.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
            "wire type must be snake_case: {wire:?}"
        );
        assert!(seen.insert(wire), "duplicate wire type: {wire:?}");
    }
}

#[test]
fn golden_host_frame_fixtures_all_route_without_drops() {
    let fixture_dir = workspace_root().join("crates/goat2-contracts/tests/fixtures/host_frame");
    let mut routed_count = 0usize;
    let mut routed_wire_types = BTreeSet::new();

    for entry in std::fs::read_dir(&fixture_dir).expect("read host_frame fixtures") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let raw = std::fs::read_to_string(&path).expect("read fixture");
        let val: Value = serde_json::from_str(&raw).expect("valid json fixture");
        let expected_type = val
            .get("type")
            .and_then(Value::as_str)
            .expect("fixture must have type");
        let routed = parse_and_route_host_frame(&raw)
            .unwrap_or_else(|e| panic!("failed to route {}: {e}", path.display()));
        assert_eq!(
            routed.wire_type,
            expected_type,
            "wire_type mismatch for {}",
            path.display()
        );
        assert_eq!(routed.kind.wire_type(), expected_type);
        assert_eq!(routed.domain, routed.kind.domain());
        assert_eq!(routed.raw_json, raw);
        routed_wire_types.insert(routed.wire_type);
        routed_count += 1;
    }

    assert!(
        routed_count >= 87,
        "expected >= 87 fixtures, got {routed_count}"
    );
    // Every previously dropped mobile HostFrame must be present and routed cleanly:
    // - 19 dropped on Android (seq 802 P0-B1)
    // - 1 dropped on iOS (`attention`, seq 802 P1-B2)
    // - 9 dropped on BOTH (seq 802 P1-B3)
    for critical_wire_type in [
        // 19 Android-dropped
        "proactive_changed",
        "bot_work_changed",
        "git_action_progress",
        "terminal_resume",
        "vcs_status_changed",
        "checkpoint_restore",
        "checkpoint_redo",
        "temporary_web_session_alert",
        "phones",
        "browser_tab_owners_caught_up",
        "thread_find_matches",
        "vcs_branch_changed",
        "workspace_watching",
        "workspace_changed",
        "pull_request_changed",
        "pull_request_refreshes",
        "fleet_usage",
        "fleet_usage_delta",
        "project_clones",
        // iOS-dropped
        "attention",
        // 9 dropped on BOTH
        "history_backfill",
        "thread_usage",
        "prompt_suggestion",
        "thread_live_work",
        "agent_cursor",
        "appearance_updated",
        "live_view_remote_changed",
        "sign_in_changed",
        "storage_cleanup_report",
        "storage_cleanup_run",
    ] {
        assert!(
            ALL_HOST_FRAME_ROUTE_KINDS
                .iter()
                .any(|k| k.wire_type() == critical_wire_type),
            "missing critical route kind: {critical_wire_type}"
        );
        assert!(
            routed_wire_types.contains(critical_wire_type),
            "expected golden fixture coverage for critical frame: {critical_wire_type}"
        );
    }
}

#[test]
fn routes_attention_history_backfill_and_resync_flags() {
    let attention_raw = r#"{
        "type": "attention",
        "subId": "sub-att",
        "events": [],
        "gap": { "from": 1, "to": 5 }
    }"#;
    let attention = parse_and_route_host_frame(attention_raw).expect("attention");
    assert_eq!(attention.kind, HostFrameRouteKind::Attention);
    assert_eq!(attention.domain, HostFrameDomain::Attention);
    assert_eq!(attention.sub_id.as_deref(), Some("sub-att"));
    assert_eq!(attention.count, Some(0));
    assert!(attention.requires_resync);

    let backfill_raw = r#"{
        "type": "history_backfill",
        "reqId": "req-bf-1",
        "threadId": "thr-1",
        "lines": [],
        "hasMore": true,
        "nextBeforeSeq": 42
    }"#;
    let backfill = parse_and_route_host_frame(backfill_raw).expect("history_backfill");
    assert_eq!(backfill.kind, HostFrameRouteKind::HistoryBackfill);
    assert_eq!(backfill.domain, HostFrameDomain::History);
    assert_eq!(backfill.req_id.as_deref(), Some("req-bf-1"));
    assert_eq!(backfill.thread_id.as_deref(), Some("thr-1"));
    assert_eq!(backfill.ok, Some(true));
    assert_eq!(backfill.sequence, Some(42));
    assert_eq!(backfill.count, Some(0));

    let ws_changed_raw = r#"{
        "type": "workspace_changed",
        "subId": "sub-ws",
        "directories": ["/repo/a"],
        "overflow": true
    }"#;
    let ws = parse_and_route_host_frame(ws_changed_raw).expect("workspace_changed");
    assert_eq!(ws.kind, HostFrameRouteKind::WorkspaceChanged);
    assert_eq!(ws.domain, HostFrameDomain::Workspace);
    assert_eq!(ws.cwd.as_deref(), Some("/repo/a"));
    assert!(ws.requires_resync);

    let ping =
        parse_and_route_host_frame(r#"{"type":"ping","at":"2026-12-21T00:00:00Z"}"#).expect("ping");
    assert_eq!(ping.kind, HostFrameRouteKind::Ping);
    assert_eq!(ping.domain, HostFrameDomain::Protocol);
}

#[test]
fn rejects_empty_invalid_json_and_unknown_host_frames() {
    assert_eq!(
        parse_and_route_host_frame("   "),
        Err(HostFrameParseError::EmptyInput)
    );
    assert!(matches!(
        parse_and_route_host_frame("{not-json"),
        Err(HostFrameParseError::InvalidJson(_))
    ));
    assert!(matches!(
        parse_and_route_host_frame(r#"{"type":"totally_unknown_frame"}"#),
        Err(HostFrameParseError::ContractDecodeFailed {
            wire_type: Some(ref t),
            ..
        }) if t == "totally_unknown_frame"
    ));
}

#[test]
fn card_changed_cards_changed_multi_machine_and_board_resync_metadata_are_accurate() {
    let fixture_dir = workspace_root().join("crates/goat2-contracts/tests/fixtures/host_frame");
    let card_changed_raw =
        std::fs::read_to_string(fixture_dir.join("card_changed.json")).expect("card_changed");
    let card_changed = parse_and_route_host_frame(&card_changed_raw).expect("route card_changed");
    assert_eq!(card_changed.kind, HostFrameRouteKind::CardChanged);
    assert!(card_changed.sequence.is_some());

    // Multi-card batch mixing two different threads/machines must NOT attribute to card 0.
    let card_val: Value = serde_json::from_str(&card_changed_raw).expect("json");
    let mut c1 = card_val["card"].clone();
    c1["id"] = serde_json::json!("thr-a");
    c1["machine"] = serde_json::json!({"nodeId": "node-a", "name": "Studio"});
    let mut c2 = card_val["card"].clone();
    c2["id"] = serde_json::json!("thr-b");
    c2["machine"] = serde_json::json!({"nodeId": "node-b", "name": "Mini"});
    let multi_batch = serde_json::json!({
        "type": "cards_changed",
        "subId": "sub-cards",
        "cards": [c1, c2],
    })
    .to_string();
    let routed_multi = parse_and_route_host_frame(&multi_batch).expect("cards_changed multi");
    assert_eq!(routed_multi.count, Some(2));
    assert_eq!(routed_multi.thread_id, None);
    assert_eq!(routed_multi.machine_node_id, None);
    assert_eq!(routed_multi.machine_name, None);

    // Same-machine batch preserves machine metadata while leaving thread_id None.
    let mut c2_same = card_val["card"].clone();
    c2_same["id"] = serde_json::json!("thr-b");
    c2_same["machine"] = serde_json::json!({"nodeId": "node-a", "name": "Studio"});
    let same_machine_batch = serde_json::json!({
        "type": "cards_changed",
        "subId": "sub-cards",
        "cards": [c1, c2_same],
    })
    .to_string();
    let routed_same = parse_and_route_host_frame(&same_machine_batch).expect("same machine");
    assert_eq!(routed_same.thread_id, None);
    assert_eq!(routed_same.machine_node_id.as_deref(), Some("node-a"));
    assert_eq!(routed_same.machine_name.as_deref(), Some("Studio"));

    // BoardUpdate::Resync sets requires_resync + error_code + error_message.
    let board_resync_raw = r#"{
        "type": "board_update",
        "boardId": "brd_1",
        "update": {
            "type": "resync",
            "boardId": "brd_1",
            "error": {
                "code": "cursor_expired",
                "message": "history compacted past cursor"
            }
        }
    }"#;
    let resync = parse_and_route_host_frame(board_resync_raw).expect("board resync");
    assert_eq!(resync.kind, HostFrameRouteKind::BoardUpdate);
    assert_eq!(resync.board_id.as_deref(), Some("brd_1"));
    assert!(resync.requires_resync);
    assert_eq!(resync.error_code.as_deref(), Some("cursor_expired"));
    assert_eq!(
        resync.error_message.as_deref(),
        Some("history compacted past cursor")
    );
}

#[test]
fn a_tab_list_marker_keeps_whether_the_list_is_complete() {
    let route = |extra: &str| {
        let raw = format!(
            r#"{{"type":"browser_tab_owners_caught_up","subId":"s","threadId":"t","ownerEpoch":"e1"{extra}}}"#
        );
        let routed = parse_and_route_host_frame(&raw).expect("caught up marker");
        assert_eq!(routed.kind, HostFrameRouteKind::BrowserTabOwnersCaughtUp);
        assert_eq!(routed.epoch.as_deref(), Some("e1"));
        serde_json::to_value(&routed).expect("serializes")["tabsComplete"].clone()
    };
    assert_eq!(route(r#","tabsComplete":true"#), true);
    assert_eq!(route(r#","tabsComplete":false"#), false);
    // Older hosts leave the field out, and so does a host whose list may be short. It says nothing about the tabs then.
    assert_eq!(route(""), Value::Null);

    let other = parse_and_route_host_frame(r#"{"type":"projects","subId":"s","projects":[]}"#)
        .expect("projects");
    assert_eq!(
        serde_json::to_value(&other).expect("serializes")["tabsComplete"],
        Value::Null
    );
}

#[test]
fn display_provider_driver_resolves_remote_numbered_accounts_and_models() {
    assert_eq!(
        infer_provider_driver_from_instance_id("antigravity-3"),
        Some("antigravity")
    );
    assert_eq!(
        infer_provider_driver_from_instance_id("antigravity_2"),
        Some("antigravity")
    );
    assert_eq!(
        infer_provider_driver_from_instance_id("antigravity3"),
        Some("antigravity")
    );
    assert_eq!(
        infer_provider_driver_from_instance_id("codex-2"),
        Some("codex")
    );
    assert_eq!(
        infer_provider_driver_from_instance_id("claude-2"),
        Some("claudeAgent")
    );
    assert_eq!(
        infer_provider_driver_from_instance_id("claudeAgent-2"),
        Some("claudeAgent")
    );
    assert_eq!(
        infer_provider_driver_from_instance_id("grok-2"),
        Some("grok")
    );
    assert_eq!(
        infer_provider_driver_from_instance_id("opencode-2"),
        Some("opencode")
    );
    assert_eq!(
        infer_provider_driver_from_instance_id("aside-2"),
        Some("aside")
    );
    assert_eq!(infer_provider_driver_from_instance_id("codexx"), None);

    assert_eq!(
        infer_provider_driver_from_model("gemini-4-neon"),
        Some("antigravity")
    );
    assert_eq!(
        infer_provider_driver_from_model("ag/claude-opus-5-5"),
        Some("antigravity")
    );
    assert_eq!(
        infer_provider_driver_from_model("claude-opus-5-5"),
        Some("claudeAgent")
    );
    assert_eq!(
        infer_provider_driver_from_model("gpt-6.1-sol"),
        Some("codex")
    );
    assert_eq!(infer_provider_driver_from_model("grok-4"), Some("grok"));
    assert_eq!(infer_provider_driver_from_model("custom-model"), None);

    let card = parse_card_metadata_json(
        r#"{
            "id": "thr_remote_ag3",
            "machine": { "nodeId": "lidge", "name": "lidge" },
            "engine": {
                "providerInstanceId": "antigravity-3",
                "modelSelection": { "instanceId": "antigravity-3", "model": "gemini-4-neon" },
                "runtimeMode": "full-access",
                "cwd": "/home/dev/goat2"
            },
            "engineRef": null
        }"#,
    )
    .expect("parses remote card");
    assert_eq!(card.engine_driver, None);
    assert_eq!(
        resolve_display_provider_driver(
            card.engine_driver.as_deref(),
            card.provider_instance_id.as_deref(),
            card.model_id.as_deref(),
        )
        .as_deref(),
        Some("antigravity")
    );

    // Explicit engineRef.driver wins over custom instanceId and model.
    assert_eq!(
        resolve_display_provider_driver(Some("antigravity"), Some("work"), Some("gpt-6.1-sol"))
            .as_deref(),
        Some("antigravity")
    );
    // Model fallback resolves custom instanceId when engineRef is absent.
    assert_eq!(
        resolve_display_provider_driver(None, Some("work-remote"), Some("gemini-4-neon"))
            .as_deref(),
        Some("antigravity")
    );

    // Retired providers must never rewrite to an active brand glyph or leak into model fallback.
    for retired in [
        "gemini-cli",
        "gemini-cli-2",
        "geminiCli",
        "cursor",
        "cursor-2",
        "cursorCloud",
        "acpRegistry_gemini",
        "acpRegistry_gemini-2",
    ] {
        assert_eq!(
            infer_provider_driver_from_instance_id(retired),
            None,
            "retired instance {retired}"
        );
        assert_eq!(
            resolve_display_provider_driver(None, Some(retired), Some("claude-opus-5-5")),
            None,
            "retired instance {retired} must not fall back to model"
        );
        assert_eq!(
            resolve_display_provider_driver(Some(retired), None, Some("gemini-4-neon")),
            None,
            "retired driver {retired} must not rewrite or fall back"
        );
    }
    assert_eq!(
        resolve_display_provider_driver(
            Some("acpRegistry"),
            Some("acpRegistry_gemini-2"),
            Some("gemini-4-neon"),
        ),
        None
    );
}
