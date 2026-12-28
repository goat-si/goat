//! Integration tests for `R-19A` UniFFI exports (`rpc_ffi` + `mobile_wire_ffi`) against real
//! `goat2_contracts::ClientFrame` schemas.

use goat2_client_ffi::mobile_wire_ffi::{
    FfiWireMachineRef, wire_build_routed_rpc_envelope, wire_build_routed_rpc_envelope_with_gates,
    wire_check_remote_command_gate, wire_classify_client_frame_machine_support,
    wire_method_supports_remote_machine, wire_method_supports_remote_machine_with_gates,
    wire_parse_remote_gate_flags_json, wire_validate_phone_client_frame,
};
use goat2_client_ffi::rpc_ffi::{
    FfiRoutedRpcError, all_supported_remote_command_gate_flags, build_routed_rpc_envelope,
    build_routed_rpc_envelope_with_gates, default_remote_command_gate_flags,
};
use goat2_contracts::ClientFrame;
use serde_json::{Value, json};

const HUB_UUID: &str = "550e8400-e29b-41d4-a716-446655440000";
const PEER_UUID: &str = "660e8400-e29b-41d4-a716-446655440222";
const PEN_NODE: &str = "gr2q7gf5lh6pzfdnurnkvputhm";

#[test]
fn ffi_build_routed_rpc_envelope_round_trips_real_client_frames_and_auto_injects_machine() {
    // 1. Canonical rpc_ffi export auto-injects machine for remote peer and decodes as ClientFrame.
    let remote_sub = build_routed_rpc_envelope(
        "subscribe_artifacts".into(),
        "{}".into(),
        PEER_UUID.into(),
        HUB_UUID.into(),
        "sub-art-1".into(),
        None,
    )
    .expect("remote subscribe_artifacts");
    assert!(remote_sub.is_remote);
    assert_eq!(remote_sub.wire_header_kind, "subscription");
    assert_eq!(
        remote_sub.injected_machine,
        Some(FfiWireMachineRef {
            node_id: PEER_UUID.into(),
            name: PEER_UUID.into(),
        })
    );
    let decoded_sub: ClientFrame =
        serde_json::from_str(&remote_sub.payload_json).expect("valid ClientFrame");
    assert!(matches!(
        decoded_sub,
        ClientFrame::SubscribeArtifacts {
            sub_id,
            machine: Some(m),
        } if sub_id == "sub-art-1" && m.node_id == PEER_UUID
    ));

    // 2. wire_* export produces byte-identical envelope with human-readable machine name.
    let flags = all_supported_remote_command_gate_flags();
    let remote_mem = wire_build_routed_rpc_envelope_with_gates(
        "memory_list_files".into(),
        "{}".into(),
        PEER_UUID.into(),
        Some("Studio".into()),
        HUB_UUID.into(),
        "req-mem-1".into(),
        Some("cid-mem-1".into()),
        Some(flags),
    )
    .expect("remote memory_list_files");
    assert_eq!(
        remote_mem.injected_machine,
        Some(FfiWireMachineRef {
            node_id: PEER_UUID.into(),
            name: "Studio".into(),
        })
    );
    let decoded_mem: ClientFrame =
        serde_json::from_str(&remote_mem.payload_json).expect("valid ClientFrame");
    assert!(matches!(
        decoded_mem,
        ClientFrame::MemoryListFiles {
            machine: Some(m),
            ..
        } if m.node_id == PEER_UUID && m.name == "Studio"
    ));

    // 3. Debug redacts payload_json.
    let remote_input = wire_build_routed_rpc_envelope(
        "send_input".into(),
        json!({ "threadId": "thr_1", "text": "SECRET_PROMPT_BODY", "mode": "followup" })
            .to_string(),
        PEER_UUID.into(),
        HUB_UUID.into(),
        "req-send-1".into(),
        Some("cid-send-1".into()),
    )
    .expect("remote send_input");
    assert!(!format!("{remote_input:?}").contains("SECRET_PROMPT_BODY"));
    let decoded_send: ClientFrame =
        serde_json::from_str(&remote_input.payload_json).expect("send_input decodes");
    assert!(matches!(
        decoded_send,
        ClientFrame::SendInput {
            machine: Some(m),
            ..
        } if m.node_id == PEER_UUID
    ));
}

#[test]
fn ffi_routed_rpc_fails_closed_on_local_only_pen_id_and_outdated_host_gates() {
    // Local-only method fails closed on remote attempt.
    assert_eq!(
        build_routed_rpc_envelope(
            "list_bot_notes".into(),
            r#"{"botId":"goat"}"#.into(),
            PEER_UUID.into(),
            HUB_UUID.into(),
            "req-1".into(),
            Some("cid-1".into()),
        ),
        Err(FfiRoutedRpcError::LocalOnlyRemoteAttempt {
            method: "list_bot_notes".into(),
        })
    );

    // Refused method (rewind_branch) fails closed on remote attempt.
    assert_eq!(
        wire_build_routed_rpc_envelope(
            "rewind_branch".into(),
            r#"{"threadId":"t1"}"#.into(),
            PEER_UUID.into(),
            HUB_UUID.into(),
            "req-1".into(),
            Some("cid-1".into()),
        ),
        Err(FfiRoutedRpcError::RemoteUnsupported {
            method: "rewind_branch".into(),
        })
    );

    // Pen transport ID rejected fail-closed.
    assert_eq!(
        build_routed_rpc_envelope(
            "send_input".into(),
            "{}".into(),
            PEN_NODE.into(),
            HUB_UUID.into(),
            "req-1".into(),
            Some("cid-1".into()),
        ),
        Err(FfiRoutedRpcError::ConflatedPenNodeId {
            field: "target_node_id".into(),
        })
    );

    // Outdated host gates refuse remote panels & provider flows via both builders and gate checker.
    let none = default_remote_command_gate_flags();
    let blocked = build_routed_rpc_envelope_with_gates(
        "provider_auth_start".into(),
        r#"{"providerInstanceId":"codex"}"#.into(),
        PEER_UUID.into(),
        Some("Studio".into()),
        HUB_UUID.into(),
        "req-auth".into(),
        Some("cid-auth".into()),
        Some(none),
    )
    .expect_err("provider_auth_start must block when remoteProviderFlows is unknown");
    assert!(matches!(
        blocked,
        FfiRoutedRpcError::RemoteCapabilityBlocked {
            ref category,
            ref code,
            ref reason,
            ..
        } if category == "provider_flows" && code == "failed_precondition" && reason == "remote_outdated"
    ));

    let gate_block = wire_check_remote_command_gate(
        "git_delete_branch".into(),
        r#"{"cwd":"/repo","branch":"old"}"#.into(),
        Some(FfiWireMachineRef {
            node_id: PEER_UUID.into(),
            name: "Studio".into(),
        }),
        none,
    )
    .expect("gate check")
    .expect("blocked without remotePanels");
    assert_eq!(gate_block.category, "panels");
    assert_eq!(gate_block.code, "unavailable");
    assert_eq!(gate_block.reason, "remote_outdated");

    let parsed_flags = wire_parse_remote_gate_flags_json(
        json!({ "type": "host_status", "remotePanels": true, "remoteBots": true }).to_string(),
    )
    .expect("parse host_status flags");
    assert!(parsed_flags.remote_panels);
    assert!(parsed_flags.remote_bots);
    assert!(!parsed_flags.remote_memory);
    assert_eq!(parsed_flags.remote_storage_supported, Some(false));
    assert_eq!(parsed_flags.multi_account_settings_supported, Some(false));
    let current = r#"{"type":"host_status","multiAccountSettings":true}"#;
    let current = wire_parse_remote_gate_flags_json(current.into()).expect("current status");
    assert_eq!(current.multi_account_settings_supported, Some(true));
    assert_eq!(
        wire_check_remote_command_gate(
            "git_delete_branch".into(),
            r#"{"cwd":"/repo","branch":"old"}"#.into(),
            Some(FfiWireMachineRef {
                node_id: PEER_UUID.into(),
                name: "Studio".into(),
            }),
            parsed_flags,
        )
        .expect("gate check"),
        None
    );

    assert!(wire_method_supports_remote_machine(
        "subscribe_artifacts".into()
    ));
    assert!(!wire_method_supports_remote_machine(
        "list_bot_notes".into()
    ));
    assert_eq!(
        wire_classify_client_frame_machine_support("open_machine".into()).as_deref(),
        Some("required_machine_ref")
    );
    assert_eq!(
        wire_classify_client_frame_machine_support("list_scheduled_tasks".into()).as_deref(),
        Some("optional_machine_ref")
    );
    assert_eq!(
        wire_classify_client_frame_machine_support("nonexistent".into()),
        None
    );

    // Local notes.* RPCs pass through cleanly on local target without machine.
    let local_notes = build_routed_rpc_envelope(
        "notes.list".into(),
        "{}".into(),
        HUB_UUID.into(),
        HUB_UUID.into(),
        "req-notes".into(),
        Some("cid-notes".into()),
    )
    .expect("local notes.list allowed");
    assert!(!local_notes.is_remote);
    let val: Value = serde_json::from_str(&local_notes.payload_json).unwrap();
    assert_eq!(val["type"], "notes.list");
    assert!(val.get("machine").is_none());

    // C-Gate Round 1 FFI regressions: Pen ID, dirty name, non-string threadId, and non-host_status
    // frames all fail closed without echoing raw untrusted JSON.
    assert_eq!(
        wire_check_remote_command_gate(
            "git_status".into(),
            "{}".into(),
            Some(FfiWireMachineRef {
                node_id: PEN_NODE.into(),
                name: "".into(),
            }),
            all_supported_remote_command_gate_flags(),
        ),
        Err(goat2_client_ffi::mobile_wire_ffi::FfiMobileWireError::ConflatedPenNodeId)
    );
    assert_eq!(
        wire_check_remote_command_gate(
            "git_status".into(),
            "{}".into(),
            Some(FfiWireMachineRef {
                node_id: PEER_UUID.into(),
                name: "Studio\n\x1b[31mFAKE".into(),
            }),
            default_remote_command_gate_flags(),
        ),
        Err(goat2_client_ffi::mobile_wire_ffi::FfiMobileWireError::InvalidMachineName)
    );
    assert!(
        wire_parse_remote_gate_flags_json(r#"{"type":"error","code":"internal"}"#.into()).is_err()
    );
    assert!(wire_parse_remote_gate_flags_json("{}".into()).is_err());
}

/// Rewind, branch switch and checkpoint restore of a thread on another machine open only with the host's own
/// remoteConversationBranching flag: no status yet, or an older host, sends nothing.
#[test]
fn branching_frames_reach_another_machine_only_through_a_host_that_forwards_them() {
    let older = r#"{"type":"host_status","remotePanels":true,"conversationBranching":true}"#;
    let older = wire_parse_remote_gate_flags_json(older.into()).expect("older status");
    let current = r#"{"type":"host_status","remoteConversationBranching":true}"#;
    let current = wire_parse_remote_gate_flags_json(current.into()).expect("current status");
    assert!(!older.remote_conversation_branching);
    let hash = "a".repeat(64);
    let redo = "b".repeat(40);
    for (method, params) in [
        (
            "rewind_branch",
            json!({"threadId":"t1","targetRunId":"r1","newText":"x","restoreCheckpointTurn":0,"expectedPlanHash":hash}),
        ),
        ("switch_branch", json!({"threadId":"t1","targetRunId":"r1"})),
        (
            "checkpoint_restore",
            json!({"threadId":"t1","checkpointId":"turn:0","dryRun":true}),
        ),
        ("checkpoint_redo", json!({"threadId":"t1","redoId":redo})),
    ] {
        let build = |flags| {
            wire_build_routed_rpc_envelope_with_gates(
                method.into(),
                params.to_string(),
                PEER_UUID.into(),
                Some("Studio".into()),
                HUB_UUID.into(),
                "req-1".into(),
                method.ends_with("_branch").then(|| "cid-1".into()),
                flags,
            )
        };
        for closed in [None, Some(older)] {
            assert_eq!(
                build(closed),
                Err(FfiRoutedRpcError::RemoteUnsupported {
                    method: method.into()
                }),
                "{method}"
            );
        }
        let sent = build(Some(current)).unwrap_or_else(|e| panic!("{method}: {e:?}"));
        let frame: ClientFrame = serde_json::from_str(&sent.payload_json).expect("client frame");
        let wire = serde_json::to_value(frame).unwrap();
        assert_eq!(wire["machine"]["nodeId"], PEER_UUID, "{method}");
        assert_eq!(wire["machine"]["name"], "Studio", "{method}");

        assert!(!wire_method_supports_remote_machine(method.into()));
        assert!(!wire_method_supports_remote_machine_with_gates(
            method.into(),
            older
        ));
        assert!(wire_method_supports_remote_machine_with_gates(
            method.into(),
            current
        ));
        let gate = |flags| {
            wire_check_remote_command_gate(
                method.into(),
                params.to_string(),
                Some(FfiWireMachineRef {
                    node_id: PEER_UUID.into(),
                    name: "Studio".into(),
                }),
                flags,
            )
            .expect("gate check")
        };
        assert_eq!(gate(older).expect("blocked").reason, "remote_outdated");
        assert_eq!(gate(current), None);
    }
}

/// The phone-side validator names the same rules as the host's phone policy.
#[test]
fn phone_validator_matches_the_host_policy_for_branching() {
    let machine = json!({"nodeId": PEER_UUID, "name": "Studio"});
    let check = |method: &str, params: Value| {
        wire_validate_phone_client_frame(method.into(), params.to_string())
    };
    let rewind = json!({"threadId":"t1","targetRunId":"r1","machine":machine});
    assert!(check("rewind_branch", rewind.clone()).valid);
    assert!(check("switch_branch", rewind.clone()).valid);
    let mut files = rewind;
    files["restoreCheckpointTurn"] = json!(0);
    let bare = check("rewind_branch", files.clone());
    assert_eq!(bare.error_code.as_deref(), Some("missing_plan_hash"));
    files["expectedPlanHash"] = json!("a".repeat(64));
    let files = check("rewind_branch", files);
    assert!(files.valid);
    assert!(
        files
            .required_scopes
            .iter()
            .any(|s| s == "filesystem:write")
    );
    let plan = |dry: bool| json!({"threadId":"t1","checkpointId":"turn:0","dryRun":dry,"expectedPlanHash":"a".repeat(64),"machine":machine});
    assert!(check("checkpoint_restore", plan(true)).valid);
    for denied in [
        check("checkpoint_restore", plan(false)),
        check(
            "checkpoint_redo",
            json!({"threadId":"t1","redoId":"b".repeat(40)}),
        ),
    ] {
        assert_eq!(denied.error_code.as_deref(), Some("local_ui_only"));
    }
}
