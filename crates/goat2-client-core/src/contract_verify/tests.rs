use super::*;
use crate::feed_projection::{project_board_update, project_inbox_item, project_thread_caught_up};
use crate::routing::{HostEnvironmentId, PenNodeId};
use serde_json::json;
use std::path::{Path, PathBuf};

const REAL_UUID_ENV: &str = "550e8400-e29b-41d4-a716-446655440000";
const REAL_PEN_NODE: &str = "gr2q7gf5lh6pzfdnurnkvputhm";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates")
        .parent()
        .expect("root")
        .to_path_buf()
}

#[test]
fn p0_26_validates_phone_client_frames_against_real_policy_and_envelope_rules() {
    let ok_res = validate_phone_client_frame(
        "send_input",
        &json!({
            "threadId": "thr_1", "text": "hello", "mode": "followup",
            "machine": { "nodeId": REAL_UUID_ENV, "name": "Studio" },
            "expectedPoolOwner": {
                "clusterId": "cluster-1", "nodeId": REAL_UUID_ENV, "generation": "2", "rosterRevision": "5"
            }
        }).to_string(),
    );
    assert!(ok_res.valid, "expected valid: {ok_res:?}");
    assert_eq!(
        validate_phone_client_frame("send_input", r#"{"type":"send_input","threadId":"thr_1"}"#)
            .error_code
            .as_deref(),
        Some("reserved_envelope_key")
    );
    assert_eq!(
        validate_phone_client_frame(
            "send_input",
            &json!({"threadId":"thr_1","machine":{"nodeId":REAL_PEN_NODE,"name":"Bad"}})
                .to_string()
        )
        .error_code
        .as_deref(),
        Some("conflated_pen_node_id")
    );
    assert_eq!(
        validate_phone_client_frame("list_bots", "{}")
            .error_code
            .as_deref(),
        Some("local_ui_only")
    );
    assert!(
        validate_phone_client_frame(
            "list_bots",
            &json!({"machine":{"nodeId":REAL_UUID_ENV,"name":"Hub"}}).to_string()
        )
        .valid
    );
    for m in [
        "bot_chat_tab",
        "reset_bot_memory",
        "clear_session",
        "subscribe_providers",
    ] {
        assert_eq!(
            validate_phone_client_frame(
                m,
                &json!({"machine":{"nodeId":REAL_UUID_ENV,"name":"Hub"}}).to_string()
            )
            .error_code
            .as_deref(),
            Some("local_ui_only"),
            "{m} with machine must fail"
        );
    }
    // Bulk delete is refused on phones with and without a machine, for the preview and the delete.
    for params in [
        json!({"threadId":"thr_parent"}),
        json!({"threadId":"thr_parent","machine":{"nodeId":REAL_UUID_ENV,"name":"Hub"}}),
        json!({"threadId":"thr_parent","threads":[{"threadId":"thr_child","seq":12}]}),
    ] {
        assert_eq!(
            validate_phone_client_frame("delete_finished_threads", &params.to_string())
                .error_code
                .as_deref(),
            Some("local_ui_only"),
            "delete_finished_threads must be refused: {params}"
        );
    }
    // Moving a thread is open to a phone; the Codex import is not.
    let moved = json!({"threadId":"thr_1","projectId":null}).to_string();
    assert!(validate_phone_client_frame("set_thread_project", &moved).valid);
    for m in ["list_codex_threads", "import_codex_threads"] {
        assert_eq!(
            validate_phone_client_frame(m, "{}").error_code.as_deref(),
            Some("local_ui_only"),
            "{m} must be refused"
        );
    }
    assert_eq!(
        validate_phone_client_frame("update_settings", r#"{"goatBotHome":"a"}"#)
            .error_code
            .as_deref(),
        Some("local_ui_only")
    );
    assert!(validate_phone_client_frame("update_settings", r#"{"promptSuggestions":true}"#).valid);
    assert_eq!(
        validate_phone_client_frame(
            "update_scheduled_task",
            r#"{"scheduledTaskId":"st-1","projectId":"p1"}"#
        )
        .error_code
        .as_deref(),
        Some("closed_frame_unknown_field")
    );
    assert!(!validate_phone_client_frame("fleet_update_check", "{}").valid);
    assert!(validate_phone_client_frame("fleet_update_check", r#"{"hosts":["local"]}"#).valid);
    assert_eq!(
        validate_phone_client_frame("workspace_list_entries", r#"{"cwd":"."}"#)
            .error_code
            .as_deref(),
        Some("relative_cwd_rejected")
    );
    assert_eq!(
        validate_phone_client_frame(
            "vcs_diff_file_contents",
            r#"{"cwd":"/repo","from":"HEAD","to":"main"}"#
        )
        .error_code
        .as_deref(),
        Some("invalid_commit_oid")
    );
    assert_eq!(
        validate_phone_client_frame("pull_request_search", r#"{"relation":"all"}"#)
            .error_code
            .as_deref(),
        Some("invalid_pr_search")
    );
    assert_eq!(
        validate_phone_client_frame(
            "pull_request_run_action",
            r#"{"input":{"action":"merge","mergeMethod":"fast_forward"}}"#
        )
        .error_code
        .as_deref(),
        Some("invalid_merge_method")
    );
    assert_eq!(
        validate_phone_client_frame(
            "pull_request_run_action",
            r#"{"input":{"action":"approve"}}"#
        )
        .error_code
        .as_deref(),
        Some("invalid_pr_action")
    );
    assert_eq!(
        validate_phone_client_frame(
            "terminal_list",
            &json!({"threadId":format!("goat2-remote:{REAL_UUID_ENV}:thr_1")}).to_string()
        )
        .error_code
        .as_deref(),
        Some("unparsed_remote_thread_id")
    );
    // C-Gate regressions: Option<Option<...>> null clear patches & team-routine prompts
    assert_eq!(
        validate_phone_client_frame(
            "update_scheduled_task",
            r#"{"scheduledTaskId":"st-1","gateScript":null}"#
        )
        .error_code
        .as_deref(),
        Some("local_ui_only")
    );
    assert_eq!(
        validate_phone_client_frame(
            "update_scheduled_task",
            r#"{"scheduledTaskId":"st-1","boundThreadId":null}"#
        )
        .error_code
        .as_deref(),
        Some("local_ui_only")
    );
    assert_eq!(
        validate_phone_client_frame("create_scheduled_task", r#"{"prompt":"team-routine:abc"}"#)
            .error_code
            .as_deref(),
        Some("local_ui_only")
    );
    assert_eq!(
        validate_phone_client_frame(
            "update_scheduled_task",
            r#"{"scheduledTaskId":"st-1","enabled":false}"#
        )
        .required_scopes,
        vec!["orchestration:operate"]
    );
    assert_eq!(
        validate_phone_client_frame(
            "update_settings",
            r#"{"promptSuggestions":true,"worktreeCleanup":null}"#
        )
        .error_code
        .as_deref(),
        Some("local_ui_only")
    );
    assert_eq!(
        validate_phone_client_frame("update_bot", &json!({
            "botId":"goat","machine":{"nodeId":REAL_UUID_ENV,"name":"Hub"},
            "expectedPoolOwner":{"clusterId":"c1","nodeId":REAL_UUID_ENV,"generation":"1","rosterRevision":"1"},
            "defaultModelSelection":{"providerInstanceId":"p","model":"m"},"defaultWorkMachineId":null
        }).to_string()).error_code.as_deref(),
        Some("local_ui_only")
    );
    // C-Gate regressions: board_action & proactive_action `tag = "action"` scopes + workspace_write_file omitted expectedVersion
    assert_eq!(
        validate_phone_client_frame("board_action", r#"{"action":{"action":"read","input":{}}}"#)
            .required_scopes,
        vec!["orchestration:read"]
    );
    assert_eq!(
        validate_phone_client_frame(
            "board_action",
            r#"{"action":{"action":"channel","input":{"op":"list"}}}"#
        )
        .required_scopes,
        vec!["orchestration:read"]
    );
    assert_eq!(
        validate_phone_client_frame("board_action", r#"{"action":{"action":"post","input":{}}}"#)
            .required_scopes,
        vec!["orchestration:operate"]
    );
    assert_eq!(
        validate_phone_client_frame("proactive_action", r#"{"action":{"action":"get_status"}}"#)
            .required_scopes,
        vec!["orchestration:read"]
    );
    assert_eq!(
        validate_phone_client_frame("proactive_action", r#"{"action":{"action":"send_draft"}}"#)
            .required_scopes,
        vec!["settings:write"]
    );
    // The host asks for the same (phone_policy_rules.rs).
    for (method, frame) in [
        (
            "update_secret_metadata",
            r#"{"id":"sec_1","patch":{"agentAccess":"never_share"}}"#,
        ),
        ("list_vault_audit", "{}"),
        ("lock_vault", "{}"),
    ] {
        let checked = validate_phone_client_frame(method, frame);
        assert_eq!(checked.required_scopes, ["settings:write"], "{method}");
    }
    assert!(
        validate_phone_client_frame(
            "workspace_write_file",
            r#"{"threadId":"thr-1","cwd":"/repo"}"#
        )
        .valid
    );
    assert_eq!(
        validate_phone_client_frame(
            "workspace_write_file",
            r#"{"threadId":"thr-1","cwd":"/repo","expectedVersion":""}"#
        )
        .error_code
        .as_deref(),
        Some("invalid_expected_version")
    );
    let backfill_local = validate_phone_client_frame(
        "history_backfill",
        r#"{"threadId":"thr-1","fromSeq":5,"beforeSeq":12,"limit":50,"maxBytes":65536}"#,
    );
    assert!(backfill_local.valid, "expected valid: {backfill_local:?}");
    assert_eq!(backfill_local.required_scopes, vec!["orchestration:read"]);
    let backfill_remote = validate_phone_client_frame(
        "history_backfill",
        &json!({
            "threadId": "thr-1",
            "machine": { "nodeId": REAL_UUID_ENV, "name": "Studio" },
            "fromSeq": 5,
            "beforeSeq": 12,
            "limit": 50
        })
        .to_string(),
    );
    assert!(backfill_remote.valid, "expected valid: {backfill_remote:?}");
    assert_eq!(backfill_remote.required_scopes, vec!["orchestration:read"]);
    let delete_upload =
        validate_phone_client_frame("delete_attachment_upload", r#"{"attachmentId":"att_1"}"#);
    assert!(delete_upload.valid, "expected valid: {delete_upload:?}");
    assert_eq!(delete_upload.required_scopes, vec!["orchestration:operate"]);
}

#[test]
fn p0_26_validates_phone_http_routes_and_pen_http_requests() {
    assert!(validate_phone_http_route("GET", "/api/assets/tok123/photo.png").valid);
    assert!(
        validate_phone_http_route(
            "GET",
            &format!("/api/bots/avatars/goat.png?machine={REAL_UUID_ENV}")
        )
        .valid
    );
    assert!(validate_phone_http_route("POST", "/api/media-gen/generate-image").valid);
    assert!(validate_phone_http_route("GET", "/api/account/room-key").valid);
    assert!(validate_phone_http_route("GET", "/api/connectors/snapshot").valid);
    for route in ["consent", "paid-gemini-key"] {
        let path = format!("/api/connectors/google-ai-transfer/{route}");
        assert!(validate_phone_http_route("POST", &path).valid, "{route}");
        assert!(!validate_phone_http_route("GET", &path).valid, "{route}");
    }
    for route in ["google-disconnect-preview", "google-disconnect-purge"] {
        let path = format!("/api/connectors/{route}");
        assert!(validate_phone_http_route("POST", &path).valid, "{path}");
        assert!(!validate_phone_http_route("GET", &path).valid, "{path}");
    }
    assert_eq!(
        validate_phone_http_route("GET", "/api/device/list")
            .error_code
            .as_deref(),
        Some("route_not_mounted")
    );
    assert_eq!(
        validate_phone_http_route("POST", "/api/device-hub/connect")
            .error_code
            .as_deref(),
        Some("route_not_mounted")
    );
    assert_eq!(
        validate_phone_http_route("GET", "/api/assets/single-seg")
            .error_code
            .as_deref(),
        Some("route_not_mounted")
    );
    assert_eq!(
        validate_phone_http_route("GET", "/api/media-gen/thumb/1")
            .error_code
            .as_deref(),
        Some("route_not_mounted")
    );
    assert_eq!(
        validate_phone_http_route(
            "GET",
            &format!("/api/bots/avatars/a.png?machine={REAL_PEN_NODE}")
        )
        .error_code
        .as_deref(),
        Some("conflated_pen_node_id")
    );
    // C-Gate regressions: ?machine= rejected on non-proxyable routes and duplicate ?machine=
    assert_eq!(
        validate_phone_http_route(
            "GET",
            &format!("/api/connectors/snapshot?machine={REAL_UUID_ENV}")
        )
        .error_code
        .as_deref(),
        Some("route_not_proxyable")
    );
    assert_eq!(
        validate_phone_http_route(
            "PUT",
            &format!("/api/media-gen/providers/openai/key?machine={REAL_UUID_ENV}")
        )
        .error_code
        .as_deref(),
        Some("route_not_proxyable")
    );
    assert_eq!(
        validate_phone_http_route(
            "GET",
            &format!("/api/bots/avatars/a.png?machine={REAL_UUID_ENV}&machine={REAL_UUID_ENV}")
        )
        .error_code
        .as_deref(),
        Some("duplicate_machine_query")
    );

    let base = json!({
        "requestId": "req-1", "nodeId": REAL_PEN_NODE, "service": "goat2",
        "timeoutMs": 30_000, "relays": [], "direct": ["192.168.1.5:4433"],
        "method": "POST", "path": "/api/media-gen/generate-image"
    });
    assert!(validate_pen_http_request(&base.to_string()).valid);
    let mut close_device = base.clone();
    close_device["path"] = json!("/api/device/close");
    close_device["bodyText"] = json!("{}");
    assert!(validate_pen_http_request(&close_device.to_string()).valid);
    let mut bad_svc = base.clone();
    bad_svc["service"] = json!("pen");
    assert_eq!(
        validate_pen_http_request(&bad_svc.to_string())
            .error_code
            .as_deref(),
        Some("invalid_service")
    );
    let mut bad_owner = base.clone();
    bad_owner["owner"] = json!("has space");
    bad_owner["ownerGen"] = json!(1);
    assert_eq!(
        validate_pen_http_request(&bad_owner.to_string())
            .error_code
            .as_deref(),
        Some("invalid_owner_fence")
    );
    let mut bad = base.clone();
    bad["timeoutMs"] = json!(180_000);
    assert_eq!(
        validate_pen_http_request(&bad.to_string())
            .error_code
            .as_deref(),
        Some("invalid_timeout_ms")
    );
    let mut fetch_body = base.clone();
    fetch_body["sinkPath"] = json!("/tmp/out.json");
    fetch_body["bodyText"] = json!("{\"prompt\":\"cat\"}");
    assert_eq!(
        validate_pen_http_request(&fetch_body.to_string())
            .error_code
            .as_deref(),
        Some("fetch_drops_body")
    );
    let mut bad_node = base;
    bad_node["nodeId"] = json!(REAL_UUID_ENV);
    assert_eq!(
        validate_pen_http_request(&bad_node.to_string())
            .error_code
            .as_deref(),
        Some("conflated_host_env_id")
    );
}

#[test]
fn golden_pen_node_id_and_phone_hello_fixtures_match_contracts_and_id_space() {
    let root = workspace_root();
    let pen_doc: Value = serde_json::from_str(
        &std::fs::read_to_string(
            root.join("packages/goat2-client/fixtures/golden/pen-node-id.json"),
        )
        .expect("read"),
    )
    .expect("parse");
    for vec in pen_doc["vectors"].as_array().expect("vectors") {
        let value = vec["value"].as_str().expect("value");
        let expected = vec["valid"].as_bool().expect("valid");
        assert_eq!(
            PenNodeId::parse(value).is_ok(),
            expected,
            "vector {value:?}"
        );
        if expected {
            assert!(
                HostEnvironmentId::parse(value).is_err(),
                "PenNodeId must not parse as HostEnvironmentId"
            );
        }
    }
    let hello_doc: Value = serde_json::from_str(
        &std::fs::read_to_string(
            root.join("packages/goat2-client/fixtures/golden/phone-hello.json"),
        )
        .expect("read"),
    )
    .expect("parse");
    for vec in hello_doc["vectors"].as_array().expect("vectors") {
        let name = vec["name"].as_str().unwrap_or("unnamed");
        let accept = vec["accept"].as_bool().expect("accept");
        let frame_val = &vec["frame"];
        let parsed = serde_json::from_value::<goat2_contracts::HostFrame>(frame_val.clone());
        if name == "another frame type" {
            assert!(!matches!(
                parsed,
                Ok(goat2_contracts::HostFrame::PhoneHello { .. })
            ));
            continue;
        }
        assert_eq!(
            matches!(parsed, Ok(goat2_contracts::HostFrame::PhoneHello { .. })),
            accept,
            "phone-hello '{name}'"
        );
        if accept {
            let env_id = frame_val["environmentId"].as_str().expect("environmentId");
            let phone_id = frame_val["phoneId"].as_str().expect("phoneId");
            assert!(HostEnvironmentId::parse(env_id).is_ok());
            assert!(PenNodeId::parse(phone_id).is_ok());
            assert_ne!(env_id, phone_id);
        }
    }
}

#[test]
fn golden_contract_fixtures_client_frame_and_host_frame_all_parse_and_classify() {
    let root = workspace_root();
    let mut client_count = 0usize;
    for entry in std::fs::read_dir(root.join("crates/goat2-contracts/tests/fixtures/client_frame"))
        .expect("dir")
    {
        let path = entry.expect("entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let raw = std::fs::read_to_string(&path).expect("read");
        let val: Value = serde_json::from_str(&raw).expect("parse");
        let _frame: goat2_contracts::ClientFrame = serde_json::from_value(val.clone())
            .unwrap_or_else(|e| panic!("ClientFrame failed on {}: {e}", path.display()));
        if let Some(mut map) = val.as_object().cloned() {
            let method = map
                .remove("type")
                .and_then(|v| v.as_str().map(str::to_owned))
                .expect("type");
            for reserved in RESERVED_ENVELOPE_KEYS {
                map.remove(*reserved);
            }
            let params = serde_json::to_string(&Value::Object(map)).expect("params");
            assert_ne!(
                validate_phone_client_frame(&method, &params)
                    .error_code
                    .as_deref(),
                Some("unknown_method"),
                "fixture {} ({method}) returned unknown_method",
                path.display()
            );
        }
        client_count += 1;
    }
    assert!(client_count >= 100);

    let (mut host_count, mut board_updates, mut caught_ups) = (0usize, 0usize, 0usize);
    for entry in std::fs::read_dir(root.join("crates/goat2-contracts/tests/fixtures/host_frame"))
        .expect("dir")
    {
        let path = entry.expect("entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let raw = std::fs::read_to_string(&path).expect("read");
        let val: Value = serde_json::from_str(&raw).expect("parse");
        let _frame: goat2_contracts::HostFrame = serde_json::from_value(val.clone())
            .unwrap_or_else(|e| panic!("HostFrame failed on {}: {e}", path.display()));
        match val.get("type").and_then(Value::as_str) {
            Some("board_update") => {
                let p = project_board_update(&raw).expect("board_update");
                assert!(
                    p.board_id.is_some(),
                    "board_update must preserve top-level boardId"
                );
                if path.file_name().and_then(|n| n.to_str()) == Some("board_update_remote.json") {
                    assert!(p.machine.is_some());
                }
                board_updates += 1;
            }
            Some("inbox") => {
                if let Some(items) = val.get("items").and_then(Value::as_array) {
                    for item in items {
                        let proj =
                            project_inbox_item(&item.to_string()).expect("project inbox item");
                        assert!(
                            proj.thread_id.is_some(),
                            "golden inbox item must have thread_id"
                        );
                        assert!(
                            !proj.summary.is_empty(),
                            "golden inbox item must have title/summary"
                        );
                    }
                }
            }
            Some("thread_caught_up") => {
                let _ = project_thread_caught_up(&raw).expect("thread_caught_up");
                caught_ups += 1;
            }
            _ => {}
        }
        host_count += 1;
    }
    assert!(host_count >= 100 && board_updates >= 2 && caught_ups >= 1);
}

/// The device routes of the paired phone, with the methods the host mounts.
const PHONE_DEVICE_ROUTES: [(&str, &str); 13] = [
    ("GET", "/api/device/state"),
    ("POST", "/api/device/list"),
    ("POST", "/api/device/action"),
    ("POST", "/api/device/input"),
    ("POST", "/api/device/close"),
    ("POST", "/api/device/shutdown"),
    ("GET", "/ws/device-stream"),
    ("GET", "/api/device/physical-ios/devices"),
    ("GET", "/api/device/physical-ios/{udid}/screenshot"),
    ("POST", "/api/device/physical-ios/{udid}/act"),
    ("GET", "/api/device-hub/vendor/serve-sim/api/screenshot"),
    ("GET", "/api/device-hub/vendor/serve-emu/api/screenshot"),
    ("GET", "/api/device-hub/vendor/serve-emu/ws"),
];

#[test]
fn phone_device_routes_match_the_ones_the_host_mounts() {
    // The router itself is the source, so a route or method added or removed there fails here.
    let source = std::fs::read_to_string(
        workspace_root().join("crates/goat2-host-ws/src/ws/phone_device_preview.rs"),
    )
    .expect("the host's phone device router");
    let (router, after) = source
        .split_once("Router::new()")
        .and_then(|(_, rest)| rest.split_once("\n}\n"))
        .and_then(|(body, _)| body.split_once(".with_state(state)"))
        .expect("the route table");
    for call in [
        ".route(",
        ".route_service(",
        ".merge(",
        ".nest",
        ".fallback",
    ] {
        assert!(!after.contains(call), "{call} after the route table");
    }
    assert!(
        router.trim_start().starts_with(".route("),
        "routes come first"
    );
    let mut mounted: Vec<(String, String)> = router
        .split(".route(")
        .skip(1)
        .map(|route| {
            assert_eq!(route.matches('"').count(), 2, "one path for each route");
            let path = route.split('"').nth(1).expect("a path");
            // Every call up to the next route: a second method, a merge or a nest is one call too many.
            let handler = route.rsplit_once('"').expect("a handler").1;
            let calls: Vec<&str> = handler
                .split('(')
                .rev()
                .skip(1)
                .map(|before| {
                    let start = before
                        .rfind(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                        .map_or(0, |at| at + 1);
                    &before[start..]
                })
                .collect();
            assert!(calls == ["get"] || calls == ["post"], "{path}: {calls:?}");
            (calls[0].to_uppercase(), path.to_owned())
        })
        .collect();
    mounted.sort();
    let mut known: Vec<(String, String)> = PHONE_DEVICE_ROUTES
        .iter()
        .map(|(method, path)| ((*method).to_owned(), (*path).to_owned()))
        .collect();
    known.sort();
    assert_eq!(mounted, known);

    for (method, path) in PHONE_DEVICE_ROUTES {
        let path = path.replace("{udid}", "00008130-001A2B3C4D5E6F7A");
        let checked = validate_phone_http_route(method, &path);
        assert!(checked.valid, "{method} {path}: {checked:?}");
        assert_eq!(checked.required_scopes, ["orchestration:operate"], "{path}");
        let other = if method == "GET" { "POST" } else { "GET" };
        assert_eq!(
            validate_phone_http_route(other, &path)
                .error_code
                .as_deref(),
            Some("route_not_mounted"),
            "{other} {path}"
        );
        assert_eq!(
            validate_phone_http_route(method, &format!("{path}?machine={REAL_UUID_ENV}"))
                .error_code
                .as_deref(),
            Some("route_not_proxyable"),
            "{path}"
        );
    }
}

#[test]
fn desktop_device_routes_stay_closed_to_the_phone() {
    for (method, path) in [
        ("POST", "/api/device/configure"),
        ("POST", "/api/device/open"),
        ("POST", "/api/device/erase"),
        ("GET", "/api/device/detail"),
        ("GET", "/api/device/events"),
        ("POST", "/api/device/adb/connect"),
        ("POST", "/api/device/close/now"),
        ("GET", "/api/device/physical-ios/agent-token"),
        ("GET", "/api/device/physical-ios/00008130/stream.hevc"),
        ("POST", "/api/device-hub/ticket"),
        ("GET", "/api/device-hub/vendor/serve-sim/helper/ws"),
    ] {
        assert_eq!(
            validate_phone_http_route(method, path)
                .error_code
                .as_deref(),
            Some("route_not_mounted"),
            "{method} {path}"
        );
    }
}

#[test]
fn project_servers_ask_for_the_scopes_the_host_checks() {
    let server = json!({"serverId": "srv_1"});
    for (method, body, scopes) in [
        (
            "project_server_list",
            json!({}),
            &["orchestration:read"][..],
        ),
        (
            "project_server_logs",
            server.clone(),
            &["orchestration:read"],
        ),
        (
            "project_server_action",
            json!({"serverId": "srv_1", "action": "restart"}),
            &["orchestration:operate"],
        ),
        (
            "project_server_stop_all",
            json!({}),
            &["orchestration:operate"],
        ),
        (
            "project_server_set_keep_running",
            json!({"serverId": "srv_1", "keepRunning": true}),
            &["orchestration:operate", "settings:write"],
        ),
    ] {
        let checked = validate_phone_client_frame(method, &body.to_string());
        assert!(checked.valid, "{method}: {checked:?}");
        assert_eq!(checked.required_scopes, scopes, "{method}");
    }
}
