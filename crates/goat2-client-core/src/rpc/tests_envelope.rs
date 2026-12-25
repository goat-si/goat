//! Exhaustive unit & contract tests for `build_routed_rpc_envelope` and `wire_map` (`R-19A`).

use crate::pipeline::canonical_host_ws_method;
use crate::rpc::{
    CLIENT_FRAME_LOCAL_ONLY, ClientFrameWireHeaderKind, MAX_RPC_FRAME_BYTES,
    RemoteCommandGateFlags, RemoteGateCategory, RoutedRpcError, build_routed_rpc_envelope,
    build_routed_rpc_envelope_with_gates,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const HUB_ENV: &str = "550e8400-e29b-41d4-a716-446655440000";
const PEER_ENV: &str = "660e8400-e29b-41d4-a716-446655440111";
const PEN_NODE_ID: &str = "gr2q7gf5lh6pzfdnurnkvputhm";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

#[test]
fn auto_injects_machine_for_remote_peers_across_all_seq_802_regression_rpcs() {
    // Covers P0-A1, P0-A2, P0-A3, P0-A4 from AUDIT_B19_DEEP_SURFACES_FFI_DONE (seq 802).
    let remote_cases: [(&str, Value, ClientFrameWireHeaderKind); 20] = [
        (
            "set_thread_project",
            json!({ "threadId": "thr_1", "projectId": null }),
            ClientFrameWireHeaderKind::Command,
        ),
        (
            "list_codex_threads",
            json!({ "archived": true }),
            ClientFrameWireHeaderKind::Command,
        ),
        (
            "import_codex_threads",
            json!({ "threadIds": ["019b7d00-0000-7000-8000-00000000000a"] }),
            ClientFrameWireHeaderKind::Command,
        ),
        (
            "forge_providers",
            json!({}),
            ClientFrameWireHeaderKind::Command,
        ),
        (
            "browse_directory",
            json!({ "path": "/tmp" }),
            ClientFrameWireHeaderKind::Command,
        ),
        (
            "computer_use_permissions",
            json!({}),
            ClientFrameWireHeaderKind::Command,
        ),
        (
            "list_computer_use_apps",
            json!({}),
            ClientFrameWireHeaderKind::Command,
        ),
        (
            "resume_computer_use",
            json!({}),
            ClientFrameWireHeaderKind::Command,
        ),
        (
            "revoke_computer_use_app",
            json!({ "bundleId": "com.apple.Terminal" }),
            ClientFrameWireHeaderKind::Command,
        ),
        (
            "rescan_global_skills",
            json!({}),
            ClientFrameWireHeaderKind::Command,
        ),
        (
            "git_delete_branch",
            json!({ "cwd": "/repo", "branch": "feat/old" }),
            ClientFrameWireHeaderKind::Command,
        ),
        (
            "memory_list_files",
            json!({}),
            ClientFrameWireHeaderKind::Command,
        ),
        (
            "create_bot",
            json!({ "name": "Ops" }),
            ClientFrameWireHeaderKind::Command,
        ),
        (
            "provider_auth_start",
            json!({ "providerInstanceId": "codex" }),
            ClientFrameWireHeaderKind::Command,
        ),
        (
            "provider_auth_logout",
            json!({ "providerInstanceId": "codex" }),
            ClientFrameWireHeaderKind::Command,
        ),
        (
            "subscribe_memory",
            json!({}),
            ClientFrameWireHeaderKind::Subscription,
        ),
        (
            "subscribe_artifacts",
            json!({}),
            ClientFrameWireHeaderKind::Subscription,
        ),
        (
            "subscribe_settings",
            json!({}),
            ClientFrameWireHeaderKind::Subscription,
        ),
        (
            "subscribe_projects",
            json!({}),
            ClientFrameWireHeaderKind::Subscription,
        ),
        (
            "subscribe_providers",
            json!({}),
            ClientFrameWireHeaderKind::Subscription,
        ),
    ];

    for (method, params, expected_header) in remote_cases {
        let env = build_routed_rpc_envelope(
            method,
            &params.to_string(),
            PEER_ENV,
            HUB_ENV,
            "req-1",
            Some("cid-1"),
        )
        .unwrap_or_else(|e| panic!("remote {method} should build: {e}"));

        assert!(env.is_remote, "{method}");
        assert_eq!(env.wire_header_kind, expected_header, "{method}");
        let injected = env.injected_machine.as_ref().expect("machine injected");
        assert_eq!(injected.node_id, PEER_ENV);
        assert_eq!(injected.name, PEER_ENV);

        let wire: Value = serde_json::from_str(&env.payload_json).expect("valid wire json");
        assert_eq!(wire["type"], method);
        assert_eq!(wire["machine"]["nodeId"], PEER_ENV);
        assert_eq!(wire["machine"]["name"], PEER_ENV);
        match expected_header {
            ClientFrameWireHeaderKind::Command => {
                assert_eq!(wire["reqId"], "req-1");
                assert_eq!(wire["clientRequestId"], "cid-1");
                assert!(wire.get("subId").is_none());
            }
            ClientFrameWireHeaderKind::Subscription => {
                assert_eq!(wire["subId"], "req-1");
                assert!(wire.get("reqId").is_none());
                assert!(wire.get("clientRequestId").is_none());
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn fails_closed_on_all_105_local_only_and_refused_remote_attempts() {
    for &method in CLIENT_FRAME_LOCAL_ONLY {
        let err = build_routed_rpc_envelope(
            method,
            "{}",
            PEER_ENV,
            HUB_ENV,
            "req-local",
            Some("cid-local"),
        )
        .expect_err(&format!("local-only `{method}` must fail closed on remote"));
        assert_eq!(
            err,
            RoutedRpcError::LocalOnlyRemoteAttempt {
                method: method.to_owned()
            }
        );

        // Even on a local target, supplying `machine` on a local-only method must fail closed.
        let with_machine = json!({ "machine": { "nodeId": HUB_ENV, "name": "Hub" } }).to_string();
        let err_local_with_machine = build_routed_rpc_envelope(
            method,
            &with_machine,
            HUB_ENV,
            HUB_ENV,
            "req-local",
            Some("cid-local"),
        )
        .expect_err(&format!(
            "local-only `{method}` with explicit machine must fail closed"
        ));
        assert_eq!(
            err_local_with_machine,
            RoutedRpcError::LocalOnlyRemoteAttempt {
                method: method.to_owned()
            }
        );
    }

    for refused in [
        "rewind_branch",
        "switch_branch",
        "checkpoint_restore",
        "checkpoint_redo",
    ] {
        assert_eq!(
            build_routed_rpc_envelope(refused, "{}", PEER_ENV, HUB_ENV, "req-1", Some("cid-1")),
            Err(RoutedRpcError::RemoteUnsupported {
                method: refused.to_owned()
            })
        );
        // Local target works without machine.
        let local = build_routed_rpc_envelope(
            refused,
            r#"{"threadId":"t1"}"#,
            HUB_ENV,
            HUB_ENV,
            "req-1",
            Some("cid-1"),
        )
        .expect("local rewind/switch allowed");
        assert!(!local.is_remote);
        assert!(local.injected_machine.is_none());
    }

    assert_eq!(
        build_routed_rpc_envelope(
            "desktop_screen_attach",
            "{}",
            PEER_ENV,
            HUB_ENV,
            "req-1",
            None
        ),
        Err(RoutedRpcError::LocalOnlyRemoteAttempt {
            method: "desktop_screen_attach".into()
        })
    );

    assert_eq!(
        build_routed_rpc_envelope(
            "unknown_rpc",
            "{}",
            PEER_ENV,
            HUB_ENV,
            "req-1",
            Some("cid-1")
        ),
        Err(RoutedRpcError::UnknownRemoteMethod {
            method: "unknown_rpc".into()
        })
    );
}

#[test]
fn enforces_remote_command_gates_id_space_conflicts_and_header_shapes() {
    // Gate check blocks outdated host when flags lack required capability.
    let none = RemoteCommandGateFlags::none();
    let blocked = build_routed_rpc_envelope_with_gates(
        "git_status",
        r#"{"cwd":"/repo"}"#,
        PEER_ENV,
        Some("Mac Studio"),
        HUB_ENV,
        "req-1",
        Some("cid-1"),
        Some(&none),
    )
    .expect_err("git_status must block when remotePanels=false");
    match blocked {
        RoutedRpcError::RemoteCapabilityBlocked { method, block } => {
            assert_eq!(method, "git_status");
            assert_eq!(block.category, RemoteGateCategory::Panels);
            assert_eq!(block.code, "unavailable");
            assert_eq!(block.reason, "remote_outdated");
            assert!(block.message.contains("Mac Studio"));
        }
        other => panic!("unexpected error: {other:?}"),
    }

    // With all flags supported, Mac Studio name is injected cleanly.
    let all = RemoteCommandGateFlags::all_supported();
    let ok = build_routed_rpc_envelope_with_gates(
        "git_status",
        r#"{"cwd":"/repo"}"#,
        PEER_ENV,
        Some("Mac Studio"),
        HUB_ENV,
        "req-1",
        Some("cid-1"),
        Some(&all),
    )
    .expect("git_status succeeds with remotePanels=true");
    assert_eq!(
        ok.injected_machine.as_ref().map(|m| m.name.as_str()),
        Some("Mac Studio")
    );
    assert!(!format!("{ok:?}").contains("/repo"));

    // Pen node IDs fail closed everywhere.
    assert_eq!(
        build_routed_rpc_envelope("send_input", "{}", PEN_NODE_ID, HUB_ENV, "r1", Some("c1")),
        Err(RoutedRpcError::ConflatedPenNodeId {
            field: "target_node_id".into()
        })
    );
    assert_eq!(
        build_routed_rpc_envelope("send_input", "{}", PEER_ENV, PEN_NODE_ID, "r1", Some("c1")),
        Err(RoutedRpcError::ConflatedPenNodeId {
            field: "transport_env_id".into()
        })
    );

    // Conflicting params.machine.nodeId fails closed.
    let conflicting = json!({
        "threadId": "thr_1",
        "machine": { "nodeId": HUB_ENV, "name": "Hub" }
    })
    .to_string();
    assert_eq!(
        build_routed_rpc_envelope(
            "send_input",
            &conflicting,
            PEER_ENV,
            HUB_ENV,
            "r1",
            Some("c1")
        ),
        Err(RoutedRpcError::ConflictingMachineTarget)
    );

    // Null machine fails closed (closed_optional_machine_ref forbids null).
    assert!(matches!(
        build_routed_rpc_envelope(
            "send_input",
            r#"{"threadId":"thr_1","machine":null}"#,
            PEER_ENV,
            HUB_ENV,
            "r1",
            Some("c1")
        ),
        Err(RoutedRpcError::InvalidMachineRef { .. })
    ));

    // Unparsed goat2-remote: threadId fails closed (including malformed prefixes, leading space,
    // non-string threadId, and secondary thread-ID fields targetThreadId / parentThreadId / sideChatOf).
    for bad_tid in [
        format!("goat2-remote:{PEER_ENV}:thr_1"),
        "goat2-remote:%ZZ:thr_1".into(),
        "goat2-remote::thr_1".into(),
        "goat2-remote:node-1:".into(),
        format!(" goat2-remote:{PEER_ENV}:thr_1"),
    ] {
        assert_eq!(
            build_routed_rpc_envelope(
                "send_input",
                &json!({ "threadId": bad_tid }).to_string(),
                PEER_ENV,
                HUB_ENV,
                "r1",
                Some("c1"),
            ),
            Err(RoutedRpcError::UnparsedRemoteThreadId)
        );
    }
    let entries = json!({ "entries": [
        { "threadId": "thr_1", "seq": 1 },
        { "threadId": format!("goat2-remote:{PEER_ENV}:thr_2"), "seq": 2 },
    ] });
    assert_eq!(
        build_routed_rpc_envelope(
            "mark_read_many",
            &entries.to_string(),
            PEER_ENV,
            HUB_ENV,
            "r1",
            Some("c1"),
        ),
        Err(RoutedRpcError::UnparsedRemoteThreadId)
    );
    for (method, field) in [
        ("merge_back", "targetThreadId"),
        ("set_thread_parent", "parentThreadId"),
        ("start_thread", "sideChatOf"),
    ] {
        assert_eq!(
            build_routed_rpc_envelope(
                method,
                &json!({ field: format!("goat2-remote:{PEER_ENV}:thr_1") }).to_string(),
                PEER_ENV,
                HUB_ENV,
                "r1",
                Some("c1"),
            ),
            Err(RoutedRpcError::UnparsedRemoteThreadId),
            "{method}.{field}"
        );
    }
    assert!(matches!(
        build_routed_rpc_envelope_with_gates(
            "list_refs",
            r#"{"threadId":123}"#,
            PEER_ENV,
            None,
            HUB_ENV,
            "r1",
            Some("c1"),
            Some(&none),
        ),
        Err(RoutedRpcError::InvalidParamsJson { .. })
    ));
    assert!(matches!(
        build_routed_rpc_envelope_with_gates(
            "git_status",
            r#"{"cwd":"/repo"}"#,
            PEER_ENV,
            Some("Studio\n\x1b[31mFAKE"),
            HUB_ENV,
            "r1",
            Some("c1"),
            Some(&all),
        ),
        Err(RoutedRpcError::InvalidMachineRef { .. })
    ));

    // Reserved keys fail closed.
    assert_eq!(
        build_routed_rpc_envelope(
            "send_input",
            r#"{"type":"send_input"}"#,
            HUB_ENV,
            HUB_ENV,
            "r1",
            Some("c1")
        ),
        Err(RoutedRpcError::ReservedEnvelopeKey { key: "type".into() })
    );

    // Missing clientRequestId on known Command fails closed.
    assert_eq!(
        build_routed_rpc_envelope("send_input", "{}", HUB_ENV, HUB_ENV, "r1", None),
        Err(RoutedRpcError::MissingClientRequestId {
            method: "send_input".into()
        })
    );

    // RequestNoClientRequestId omits clientRequestId even if passed, matching closed frames.
    let board = build_routed_rpc_envelope(
        "subscribe_board",
        r#"{"boardId":"brd_1"}"#,
        PEER_ENV,
        HUB_ENV,
        "req-board-1",
        Some("ignored-cid"),
    )
    .expect("subscribe_board builds");
    assert_eq!(
        board.wire_header_kind,
        ClientFrameWireHeaderKind::RequestNoClientRequestId
    );
    let parsed_board: goat2_contracts::ClientFrame =
        serde_json::from_str(&board.payload_json).expect("deserializes as closed ClientFrame");
    assert!(matches!(
        parsed_board,
        goat2_contracts::ClientFrame::SubscribeBoard {
            machine: Some(_),
            ..
        }
    ));

    // RequiredMachineRef auto-injects machine even on local calls.
    let open = build_routed_rpc_envelope(
        "open_machine",
        "{}",
        HUB_ENV,
        HUB_ENV,
        "req-open",
        Some("cid-open"),
    )
    .expect("open_machine builds");
    let parsed_open: goat2_contracts::ClientFrame =
        serde_json::from_str(&open.payload_json).expect("open_machine deserializes");
    assert!(matches!(
        parsed_open,
        goat2_contracts::ClientFrame::OpenMachine { .. }
    ));

    // Local OptionalMachineRef strips redundant self-machine so local phone guards stay happy.
    let self_mem = build_routed_rpc_envelope(
        "memory_list_files",
        &json!({ "machine": { "nodeId": HUB_ENV, "name": "Hub" } }).to_string(),
        HUB_ENV,
        HUB_ENV,
        "req-mem",
        Some("cid-mem"),
    )
    .expect("local memory_list_files strips self machine");
    let mem_json: Value = serde_json::from_str(&self_mem.payload_json).unwrap();
    assert!(mem_json.get("machine").is_none());

    // Bare remote frame (terminal_input) emits type + machine, no reqId/subId/clientRequestId.
    let term_in = build_routed_rpc_envelope(
        "terminal_input",
        r#"{"terminalId":"term-1","data":"ls\n"}"#,
        PEER_ENV,
        HUB_ENV,
        "",
        None,
    )
    .expect("terminal_input builds");
    assert_eq!(term_in.wire_header_kind, ClientFrameWireHeaderKind::Bare);
    let parsed_term: goat2_contracts::ClientFrame =
        serde_json::from_str(&term_in.payload_json).expect("terminal_input deserializes");
    assert!(matches!(
        parsed_term,
        goat2_contracts::ClientFrame::TerminalInput {
            machine: Some(_),
            ..
        }
    ));

    // Oversized params_json fails closed.
    let huge = format!(r#"{{"pad":"{}"}}"#, "x".repeat(MAX_RPC_FRAME_BYTES));
    assert!(matches!(
        build_routed_rpc_envelope("send_input", &huge, HUB_ENV, HUB_ENV, "r1", Some("c1")),
        Err(RoutedRpcError::PayloadTooLarge { .. })
    ));
}

#[test]
fn golden_client_frame_fixtures_round_trip_through_build_routed_rpc_envelope() {
    let dir = workspace_root().join("crates/goat2-contracts/tests/fixtures/client_frame");
    let mut tested = 0usize;
    for entry in std::fs::read_dir(&dir).expect("read fixtures dir") {
        let path = entry.expect("entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let raw = std::fs::read_to_string(&path).expect("read fixture");
        let val: Value = serde_json::from_str(&raw).expect("parse fixture");
        // Verify fixture itself is valid ClientFrame first.
        let _: goat2_contracts::ClientFrame = serde_json::from_value(val.clone())
            .unwrap_or_else(|e| panic!("invalid fixture {}: {e}", path.display()));
        let mut map = val.as_object().cloned().expect("object");
        let method = map
            .remove("type")
            .and_then(|v| v.as_str().map(str::to_owned))
            .expect("type");
        let req_id = map
            .remove("reqId")
            .or_else(|| map.remove("subId"))
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        let cid = map
            .remove("clientRequestId")
            .and_then(|v| v.as_str().map(str::to_owned));

        // Skip fixtures that deliberately contain invalid Pen IDs or ScreenRelayMachine remote targets.
        let target_node = map
            .get("machine")
            .and_then(|m| m.get("nodeId"))
            .and_then(Value::as_str)
            .filter(|id| crate::routing::is_valid_host_environment_id(id))
            .unwrap_or(HUB_ENV)
            .to_owned();
        if map.get("machine").is_some()
            && method != "desktop_screen_attach"
            && map
                .get("machine")
                .and_then(|m| m.get("nodeId"))
                .and_then(Value::as_str)
                .is_some_and(|id| !crate::routing::is_valid_host_environment_id(id))
        {
            continue;
        }
        // If fixture has machine equal to HUB_ENV on a refused method, keep local.
        let params_str = serde_json::to_string(&Value::Object(map)).expect("serialize params");
        let built = build_routed_rpc_envelope(
            &method,
            &params_str,
            &target_node,
            HUB_ENV,
            &req_id,
            cid.as_deref(),
        )
        .unwrap_or_else(|e| panic!("fixture {} ({method}) failed: {e}", path.display()));
        let _: goat2_contracts::ClientFrame = serde_json::from_str(&built.payload_json)
            .unwrap_or_else(|e| {
                panic!(
                    "rebuilt fixture {} ({method}) failed ClientFrame decode: {e}\npayload={}",
                    path.display(),
                    built.payload_json
                )
            });
        tested += 1;
    }
    assert!(
        tested >= 100,
        "expected >=100 golden fixtures, got {tested}"
    );
}

#[test]
fn wire_map_passes_canonical_notes_methods_through_unchanged() {
    for method in ["notes.list", "notes.create", "notes.update", "notes.write"] {
        assert_eq!(
            canonical_host_ws_method(method),
            method,
            "{method} must pass through wire_map unchanged"
        );
    }
    // Non-notes legacy domain remaps remain intact.
    assert_eq!(canonical_host_ws_method("memory.list"), "memory_list_files");
    assert_eq!(
        canonical_host_ws_method("memory.write"),
        "memory_write_file"
    );
    assert_eq!(canonical_host_ws_method("git.commit"), "git_run_action");
    assert_eq!(
        canonical_host_ws_method("live_view.control.acquire"),
        "live_view_take_control"
    );
}
