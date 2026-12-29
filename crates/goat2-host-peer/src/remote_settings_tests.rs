use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::json;

use crate::access::PeerAccess;
use crate::peer::{PeerCapability, PeerRole};

use super::*;

#[derive(Debug, Deserialize)]
struct SettingsEnvelope {
    #[serde(deserialize_with = "deserialize_ui_settings")]
    frame: Box<ClientFrame>,
}

#[test]
fn deserialize_ui_settings_accepts_allowlisted_frames() {
    let valid_frames = [
        json!({"type":"reset_bot_memory", "reqId":"reset", "clientRequestId":"key", "botId":"goat",
            "expectedPoolOwner":{"nodeId":"hub","clusterId":"pool","generation":"1","rosterRevision":"1"}}),
        json!({ "type": "subscribe_settings", "subId": "sub-s" }),
        json!({ "type": "subscribe_providers", "subId": "sub-p" }),
        json!({
            "type": "update_settings",
            "reqId": "r1",
            "clientRequestId": "c1",
            "computerUseEnabled": false
        }),
        json!({
            "type": "set_provider_instance",
            "reqId": "r2",
            "clientRequestId": "c2",
            "instanceId": "codex",
            "driver": "codex",
            "enabled": true,
            "config": { "binaryPath": "/opt/homebrew/bin/codex" }
        }),
        json!({
            "type": "delete_provider_instance",
            "reqId": "r3",
            "clientRequestId": "c3",
            "instanceId": "codex-work"
        }),
        json!({
            "type": "refresh_providers",
            "reqId": "r4",
            "clientRequestId": "c4",
            "instanceId": "codex",
            "refreshModels": true
        }),
        json!({ "type": "provider_install_start", "reqId": "r5", "clientRequestId": "c5", "instanceId": "codex" }),
        json!({
            "type": "provider_install_cancel",
            "reqId": "r6",
            "clientRequestId": "c6",
            "instanceId": "codex",
            "operationId": "op-1"
        }),
        json!({ "type": "provider_auth_logout", "reqId": "r7", "clientRequestId": "c7", "instanceId": "codex" }),
    ];
    for raw in valid_frames {
        let parsed: SettingsEnvelope = serde_json::from_value(json!({ "frame": raw }))
            .expect("allowlisted settings frame must deserialize");
        assert!(settings_machine(&parsed.frame).is_none());
        if matches!(*parsed.frame, ClientFrame::ResetBotMemory { .. }) {
            assert!(needs_thread_control(&parsed.frame));
            assert!(is_mutating_settings_frame(&parsed.frame));
            let mut forwarded = serde_json::to_value(&parsed.frame).unwrap();
            forwarded["machine"] = json!({"nodeId":"other","name":"Other"});
            assert!(
                serde_json::from_value::<SettingsEnvelope>(json!({"frame":forwarded})).is_err()
            );
        }
    }
}

#[test]
fn deserialize_ui_settings_rejects_disallowed_frames() {
    let disallowed = [
        json!({ "type": "unknown_settings_op", "reqId": "r" }),
        json!({ "type": "send_input", "reqId": "r", "clientRequestId": "c", "threadId": "t1", "text": "hi" }),
        json!({ "type": "delete_thread", "reqId": "r", "clientRequestId": "c", "threadId": "t1" }),
        json!({ "type": "provider_auth_start", "reqId": "r", "clientRequestId": "c", "instanceId": "codex" }),
        // Sign-in answers can carry an API key: they never cross Pen 2.
        json!({
            "type": "provider_auth_respond",
            "reqId": "r",
            "clientRequestId": "c",
            "instanceId": "codex",
            "flowId": "f",
            "interactionId": "i",
            "response": { "type": "credentials", "values": { "apiKey": "sk-x" } }
        }),
        json!({ "type": "search_acp_registry", "reqId": "r", "clientRequestId": "c", "query": "ki" }),
        json!({ "type": "workspace_read_file", "reqId": "r", "clientRequestId": "c", "cwd": "/repo", "relativePath": "a", "threadId": "t1" }),
        json!("not-an-object"),
        json!({ "reqId": "r" }),
    ];
    for frame in disallowed {
        let err = serde_json::from_value::<SettingsEnvelope>(json!({ "frame": frame }))
            .expect_err("disallowed frame must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("unsupported UI settings frame")
                || msg.contains("expected UI settings frame")
                || msg.contains("missing UI settings frame type"),
            "unexpected error for {frame}: {msg}"
        );
    }
}

#[test]
fn deserialize_ui_settings_rejects_machine_field() {
    for machine_val in [
        json!({ "nodeId": "device-c", "name": "Mac C" }),
        Value::Null,
    ] {
        let frame = json!({
            "type": "update_settings",
            "reqId": "r1",
            "clientRequestId": "c1",
            "computerUseEnabled": false,
            "machine": machine_val
        });
        let err = serde_json::from_value::<SettingsEnvelope>(json!({ "frame": frame }))
            .expect_err("machine field must be rejected to prevent two-hop forwarding");
        assert!(
            err.to_string().contains("must not carry machine"),
            "unexpected error: {err}"
        );
    }
}

#[test]
fn mutating_classification_and_clear_machine_work() {
    let mut upd: ClientFrame = serde_json::from_value(json!({
        "type": "update_settings",
        "reqId": "r1",
        "clientRequestId": "c1",
        "computerUseEnabled": true,
        "machine": { "nodeId": "dev-b", "name": "Mac Studio" }
    }))
    .unwrap();
    assert!(is_mutating_settings_frame(&upd));
    assert_eq!(settings_machine(&upd).unwrap().node_id, "dev-b");
    assert!(clear_settings_machine(&mut upd));
    assert!(settings_machine(&upd).is_none());

    let refresh: ClientFrame = serde_json::from_value(json!({
        "type": "refresh_providers",
        "reqId": "r2",
        "clientRequestId": "c2"
    }))
    .unwrap();
    assert!(!is_mutating_settings_frame(&refresh));

    let sub: ClientFrame = serde_json::from_value(json!({
        "type": "subscribe_settings",
        "subId": "s1"
    }))
    .unwrap();
    assert!(!is_mutating_settings_frame(&sub));
}

#[test]
fn provider_setup_frames_target_a_machine_mutate_and_need_their_capability() {
    for raw in [
        json!({ "type": "provider_install_start", "reqId": "r", "clientRequestId": "c", "instanceId": "codex" }),
        json!({ "type": "provider_install_cancel", "reqId": "r", "clientRequestId": "c", "instanceId": "codex", "operationId": "op-1" }),
        json!({ "type": "provider_auth_logout", "reqId": "r", "clientRequestId": "c", "instanceId": "codex" }),
    ] {
        let mut with_machine = raw.clone();
        with_machine["machine"] = json!({ "nodeId": "dev-b", "name": "Mac Studio" });
        let mut frame: ClientFrame = serde_json::from_value(with_machine).unwrap();
        assert!(is_provider_setup_frame(&frame), "{raw}");
        assert!(is_mutating_settings_frame(&frame), "{raw}");
        assert_eq!(settings_machine(&frame).unwrap().node_id, "dev-b");
        assert!(clear_settings_machine(&mut frame));
        assert!(settings_machine(&frame).is_none());
    }
    let update: ClientFrame = serde_json::from_value(json!({
        "type": "update_settings", "reqId": "r", "clientRequestId": "c", "computerUseEnabled": true
    }))
    .unwrap();
    assert!(!is_provider_setup_frame(&update));
    assert!(
        crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_UI_REMOTE_PROVIDER_SETUP)
    );
}

#[test]
fn manage_settings_capability_is_full_peer_only() {
    let access = PeerAccess::new("self-node");
    access.set_members(BTreeSet::from([
        "peer-node".to_owned(),
        "worker-node".to_owned(),
        "voter-node".to_owned(),
        "phone-node".to_owned(),
        "revoked-peer".to_owned(),
    ]));
    access.set_member_role("peer-node", PeerRole::Peer);
    access.set_member_role("worker-node", PeerRole::Worker);
    access.set_member_role("voter-node", PeerRole::Voter);
    access.set_member_role("phone-node", PeerRole::Phone);
    access.set_member_role("revoked-peer", PeerRole::Peer);
    access.revoke_member("revoked-peer");

    assert!(access.peer_may("peer-node", PeerCapability::ManageSettings));
    // Stronger than thread dispatch: Workers have RemoteDispatch but must NOT get ManageSettings.
    assert!(access.peer_may("worker-node", PeerCapability::RemoteDispatch));
    assert!(!access.peer_may("worker-node", PeerCapability::ManageSettings));
    assert!(!access.peer_may("voter-node", PeerCapability::ManageSettings));
    assert!(!access.peer_may("phone-node", PeerCapability::ManageSettings));
    assert!(!access.peer_may("revoked-peer", PeerCapability::ManageSettings));
    assert!(!access.peer_may("self-node", PeerCapability::ManageSettings));
    assert!(!access.peer_may("unknown-node", PeerCapability::ManageSettings));
}

#[derive(Debug, Deserialize)]
struct ProviderFlowEnvelope {
    #[serde(deserialize_with = "deserialize_ui_provider_flow")]
    frame: Box<ClientFrame>,
}

#[test]
fn deserialize_ui_provider_flow_accepts_every_provider_step_and_nothing_else() {
    let steps = [
        json!({ "type": "provider_auth_start", "reqId": "r3", "clientRequestId": "c3", "instanceId": "codex", "methodId": "device" }),
        json!({ "type": "provider_auth_respond", "reqId": "r4", "clientRequestId": "c4", "instanceId": "codex",
            "flowId": "f", "interactionId": "i", "response": { "type": "credentials", "values": { "apiKey": "k" } } }),
        json!({ "type": "provider_auth_cancel", "reqId": "r5", "clientRequestId": "c5", "instanceId": "codex", "flowId": "f" }),
        json!({ "type": "accept_acp_registry_url_auth", "reqId": "r7", "clientRequestId": "c7", "instanceId": "x", "elicitationId": "e" }),
        json!({ "type": "search_acp_registry", "reqId": "r8", "clientRequestId": "c8", "query": "q" }),
        json!({ "type": "prepare_acp_registry_agent", "reqId": "r9", "clientRequestId": "c9", "agentId": "a" }),
        json!({ "type": "list_acp_registry_sessions", "reqId": "r10", "clientRequestId": "c10", "instanceId": "x", "projectId": "p", "cursor": "next" }),
        json!({ "type": "update_provider", "reqId": "r11", "clientRequestId": "c11", "instanceId": "codex" }),
        json!({ "type": "provider_install_remove", "reqId": "r12", "clientRequestId": "c12", "instanceId": "codex" }),
        json!({ "type": "provider_auth_complete", "reqId": "r13", "clientRequestId": "c13", "instanceId": "codex",
            "flowId": "f", "callbackUrl": "http://localhost:1455/auth/callback?code=c&state=s" }),
        json!({ "type": "uninstall_acp_registry_managed_binary", "reqId": "r14", "clientRequestId": "c14", "agentId": "a" }),
    ];
    for raw in steps {
        let parsed: ProviderFlowEnvelope = serde_json::from_value(json!({ "frame": raw.clone() }))
            .unwrap_or_else(|e| panic!("{raw}: {e}"));
        assert!(is_provider_flow_frame(&parsed.frame));
        assert!(provider_flow_machine(&parsed.frame).is_none());
        assert_eq!(
            is_mutating_provider_flow_frame(&parsed.frame),
            raw["type"] != "search_acp_registry" && raw["type"] != "list_acp_registry_sessions"
        );
    }
    for raw in [
        json!({ "type": "update_settings", "reqId": "r", "clientRequestId": "c", "computerUseEnabled": false }),
        json!({ "type": "set_provider_instance", "reqId": "r", "clientRequestId": "c", "instanceId": "codex", "driver": "codex", "enabled": true }),
        json!({ "type": "send_input", "reqId": "r", "clientRequestId": "c", "threadId": "t", "text": "hi" }),
        // Install, cancel and sign-out ride UiSettings (MESH_CAP_UI_REMOTE_PROVIDER_SETUP).
        json!({ "type": "provider_install_start", "reqId": "r1", "clientRequestId": "c1", "instanceId": "codex" }),
        json!({ "type": "provider_auth_logout", "reqId": "r6", "clientRequestId": "c6", "instanceId": "codex" }),
    ] {
        assert!(serde_json::from_value::<ProviderFlowEnvelope>(json!({ "frame": raw })).is_err());
    }
}

#[test]
fn deserialize_ui_provider_flow_refuses_a_second_hop_and_never_quotes_a_typed_secret() {
    let two_hop = json!({ "frame": { "type": "provider_auth_start", "reqId": "r", "clientRequestId": "c",
        "instanceId": "codex", "machine": { "nodeId": "n", "name": "N" } } });
    assert!(serde_json::from_value::<ProviderFlowEnvelope>(two_hop).is_err());
    let secret = "sk-never-quoted-4f1a";
    let bad = json!({ "frame": { "type": "provider_auth_respond", "reqId": "r", "clientRequestId": "c",
        "instanceId": "codex", "flowId": "f", "interactionId": "i",
        "response": { "type": "credentials", "values": secret } } });
    let error = serde_json::from_value::<ProviderFlowEnvelope>(bad).unwrap_err();
    assert!(!error.to_string().contains(secret), "{error}");
    // A pasted sign-in address holds the sign-in code: never quoted either, never two hops.
    let code = "CODE-never-quoted-8e2b";
    let bad = json!({ "frame": { "type": "provider_auth_complete", "reqId": "r", "clientRequestId": "c",
        "instanceId": "codex", "flowId": "f", "callbackUrl": { "code": code } } });
    let error = serde_json::from_value::<ProviderFlowEnvelope>(bad).unwrap_err();
    assert!(!error.to_string().contains(code), "{error}");
    let two_hop = json!({ "frame": { "type": "update_provider", "reqId": "r", "clientRequestId": "c",
        "instanceId": "codex", "machine": { "nodeId": "n", "name": "N" } } });
    assert!(serde_json::from_value::<ProviderFlowEnvelope>(two_hop).is_err());
}

#[test]
fn provider_steps_need_control_threads_and_are_denied_to_workers_voters_and_phones() {
    use crate::rpc::PeerRpcBody;
    let body: PeerRpcBody = serde_json::from_value(json!({
        "op": "ui_provider_flow",
        "frame": { "type": "provider_auth_start", "reqId": "r", "clientRequestId": "c", "instanceId": "codex" }
    }))
    .unwrap();
    assert_eq!(
        crate::access::required_peer_rpc_capability(&body),
        PeerCapability::ControlThreads
    );
    let access = PeerAccess::new("self-node");
    access.set_members(BTreeSet::from([
        "self-node".to_owned(),
        "peer-node".to_owned(),
        "worker-node".to_owned(),
        "voter-node".to_owned(),
        "phone-node".to_owned(),
    ]));
    access.set_member_role("worker-node", PeerRole::Worker);
    access.set_member_role("voter-node", PeerRole::Voter);
    access.set_member_role("phone-node", PeerRole::Phone);
    assert!(access.peer_may("peer-node", PeerCapability::ControlThreads));
    for node in ["worker-node", "voter-node", "phone-node"] {
        assert!(
            !access.peer_may(node, PeerCapability::ControlThreads),
            "{node}"
        );
    }
}

#[test]
fn moving_threads_to_an_account_needs_control_threads() {
    let needed = |edit: serde_json::Value| {
        let body: crate::rpc::PeerRpcBody = serde_json::from_value(json!({
            "op": "ui_patch_provider_accounts", "clientRequestId": "c", "driver": "codex", "edit": edit,
        }))
        .unwrap();
        crate::access::required_peer_rpc_capability(&body)
    };
    let set_default = json!({ "kind": "set_default", "instanceId": "codex-2" });
    assert_eq!(needed(set_default), PeerCapability::ManageSettings);
    let move_threads = json!({ "kind": "move_threads", "instanceId": "codex-2" });
    assert_eq!(needed(move_threads), PeerCapability::ControlThreads);
}

#[test]
fn skills_mcp_frames_target_a_machine_and_need_their_capability() {
    let machine = json!({ "nodeId": "dev-b", "name": "Mac Studio" });
    for (raw, mutating) in [
        (
            json!({ "type": "rescan_global_skills", "reqId": "r", "clientRequestId": "c" }),
            false,
        ),
        (
            json!({ "type": "remove_global_skill", "reqId": "r", "clientRequestId": "c", "name": "goat:demo" }),
            true,
        ),
        (
            json!({ "type": "remove_mcp_server", "reqId": "r", "clientRequestId": "c", "name": "linear" }),
            true,
        ),
        (
            json!({
                "type": "patch_mcp_server", "reqId": "r", "clientRequestId": "c", "name": "linear",
                "enabled": false, "removeKeys": ["Authorization"]
            }),
            true,
        ),
    ] {
        // Decodes on the target without machine.
        let parsed: SettingsEnvelope = serde_json::from_value(json!({ "frame": raw.clone() }))
            .unwrap_or_else(|e| panic!("{raw}: {e}"));
        assert!(is_skills_mcp_frame(&parsed.frame), "{raw}");
        assert!(skills_mcp_refusal(&parsed.frame).is_none(), "{raw}");
        assert_eq!(is_mutating_settings_frame(&parsed.frame), mutating, "{raw}");
        assert!(!is_provider_setup_frame(&parsed.frame), "{raw}");

        let mut with_machine = raw.clone();
        with_machine["machine"] = machine.clone();
        let mut frame: ClientFrame = serde_json::from_value(with_machine.clone()).unwrap();
        assert_eq!(settings_machine(&frame).unwrap().node_id, "dev-b", "{raw}");
        assert!(clear_settings_machine(&mut frame));
        assert!(settings_machine(&frame).is_none());
        // Two hops: a frame that still names a machine never decodes on the target.
        assert!(
            serde_json::from_value::<SettingsEnvelope>(json!({ "frame": with_machine })).is_err(),
            "{raw}"
        );
    }
    assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_UI_REMOTE_SKILLS_MCP));
}

#[test]
fn thread_skills_rescan_stays_a_panel_frame() {
    // With a thread the rescan reads that thread's skills (remote panel path, `remoteSkills`).
    let mut frame: ClientFrame = serde_json::from_value(json!({
        "type": "rescan_global_skills", "reqId": "r", "clientRequestId": "c", "threadId": "t1",
        "machine": { "nodeId": "dev-b", "name": "Mac Studio" }
    }))
    .unwrap();
    assert!(settings_machine(&frame).is_none());
    assert!(!clear_settings_machine(&mut frame));
}

#[test]
fn skills_mcp_frames_take_whole_mcp_servers_and_refuse_threads_and_folders_on_the_target() {
    // A full MCP server (command, arguments, URL, secret values) decodes on a target that
    // advertises ui_remote_settings.mcp_edit/1, and a home host routes it by its machine.
    for raw in [
        json!({
            "type": "upsert_mcp_server", "reqId": "r", "clientRequestId": "c", "name": "db",
            "server": { "transport": "stdio", "command": "/bin/db-mcp", "args": ["--ro"] }
        }),
        json!({
            "type": "upsert_mcp_server", "reqId": "r", "clientRequestId": "c", "name": "linear",
            "server": { "transport": "http", "url": "https://mcp.linear.app/sse",
                "headers": { "Authorization": { "kind": "value", "value": "Bearer sk-x" } } }
        }),
    ] {
        let envelope: SettingsEnvelope =
            serde_json::from_value(json!({ "frame": raw.clone() })).unwrap();
        assert!(is_mcp_edit_frame(&envelope.frame), "{raw}");
        assert!(is_mutating_settings_frame(&envelope.frame), "{raw}");
        let mut with_machine = raw.clone();
        with_machine["machine"] = json!({ "nodeId": "dev-b", "name": "Mac Studio" });
        let frame: ClientFrame = serde_json::from_value(with_machine.clone()).unwrap();
        assert_eq!(
            settings_machine(&frame).map(|m| m.node_id.as_str()),
            Some("dev-b")
        );
        // The target never takes one naming a machine (no second hop).
        assert!(
            serde_json::from_value::<SettingsEnvelope>(json!({ "frame": with_machine })).is_err()
        );
    }
    // A malformed one is refused without quoting it: its env and headers carry secrets.
    let bad = json!({
        "type": "upsert_mcp_server", "reqId": "r", "clientRequestId": "c", "name": "linear",
        "server": { "transport": "http", "url": 7,
            "headers": { "Authorization": { "kind": "value", "value": "Bearer sk-canary-123" } } }
    });
    let Err(err) = serde_json::from_value::<SettingsEnvelope>(json!({ "frame": bad })) else {
        panic!("malformed frame refused");
    };
    let err = err.to_string();
    assert!(!err.contains("sk-canary-123"), "{err}");
    // Only the target's own global roots: no thread, no folder of the sender.
    for raw in [
        json!({ "type": "rescan_global_skills", "reqId": "r", "clientRequestId": "c", "threadId": "t1" }),
        json!({ "type": "rescan_global_skills", "reqId": "r", "clientRequestId": "c", "cwd": "/Users/x/repo" }),
    ] {
        let frame: ClientFrame = serde_json::from_value(raw.clone()).unwrap();
        assert!(skills_mcp_refusal(&frame).is_some(), "{raw}");
        assert!(
            serde_json::from_value::<SettingsEnvelope>(json!({ "frame": raw.clone() })).is_err(),
            "target must refuse {raw}"
        );
    }
}

#[test]
fn storage_frames_target_a_machine_and_need_their_capability() {
    let machine = json!({ "nodeId": "dev-b", "name": "Mac Studio" });
    let mut run: ClientFrame = serde_json::from_value(json!({
        "type": "run_storage_cleanup", "reqId": "r", "clientRequestId": "c",
        "background": true, "machine": machine
    }))
    .unwrap();
    assert!(is_storage_frame(&run));
    assert!(is_mutating_settings_frame(&run));
    assert!(!is_provider_setup_frame(&run));
    assert_eq!(settings_machine(&run).unwrap().node_id, "dev-b");
    assert!(clear_settings_machine(&mut run));
    assert!(settings_machine(&run).is_none());

    let mut sub: ClientFrame = serde_json::from_value(json!({
        "type": "subscribe_storage_cleanup", "subId": "s", "machine": machine
    }))
    .unwrap();
    assert!(is_storage_frame(&sub));
    assert!(!is_mutating_settings_frame(&sub));
    assert_eq!(settings_machine(&sub).unwrap().node_id, "dev-b");
    assert!(clear_settings_machine(&mut sub));
    assert!(settings_machine(&sub).is_none());

    // The run and the feed's snapshot cross as unary settings requests.
    for allowed in [
        json!({ "type": "run_storage_cleanup", "reqId": "r", "clientRequestId": "c", "background": true }),
        json!({ "type": "subscribe_storage_cleanup", "subId": "s" }),
    ] {
        let parsed: SettingsEnvelope = serde_json::from_value(json!({ "frame": allowed }))
            .expect("storage frame is allowlisted");
        assert!(is_storage_frame(&parsed.frame));
    }
    for refused in [
        json!({ "type": "respond_worktree_cleanup_preview", "reqId": "r", "clientRequestId": "c",
                "previewId": "p", "response": "confirm" }),
        json!({ "type": "run_storage_cleanup", "reqId": "r", "clientRequestId": "c", "machine": machine }),
        json!({ "type": "subscribe_storage_cleanup", "subId": "s", "machine": machine }),
    ] {
        assert!(
            serde_json::from_value::<SettingsEnvelope>(json!({ "frame": refused })).is_err(),
            "{refused}"
        );
    }
    assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_UI_REMOTE_STORAGE));
}

#[test]
fn codex_hooks_settings_boundary_refuses_cwd_or_thread_and_tracks_mutation() {
    let machine = json!({ "nodeId": "dev-b", "name": "Mac Studio" });
    let mut list: ClientFrame = serde_json::from_value(json!({
        "type": "codex_hooks",
        "reqId": "r1",
        "clientRequestId": "c1",
        "request": { "op": "list", "instanceId": "codex" },
        "machine": machine
    }))
    .unwrap();
    assert!(is_codex_hooks_frame(&list));
    assert!(!is_mutating_settings_frame(&list));
    assert_eq!(settings_machine(&list).unwrap().node_id, "dev-b");
    assert!(clear_settings_machine(&mut list));
    assert!(settings_machine(&list).is_none());

    let mut update: ClientFrame = serde_json::from_value(json!({
        "type": "codex_hooks",
        "reqId": "r2",
        "clientRequestId": "c2",
        "request": {
            "op": "update",
            "instanceId": "codex",
            "updates": [{ "hookId": "codex_hook_0123456789abcdef0123456789abcdef", "trustedHash": "a/b" }]
        },
        "machine": machine
    }))
    .unwrap();
    assert!(is_codex_hooks_frame(&update));
    assert!(is_mutating_settings_frame(&update));
    assert_eq!(settings_machine(&update).unwrap().node_id, "dev-b");
    assert!(clear_settings_machine(&mut update));
    assert!(settings_machine(&update).is_none());

    for allowed in [
        json!({ "type": "codex_hooks", "reqId": "r", "clientRequestId": "c", "request": { "op": "list", "instanceId": "codex" } }),
        json!({
            "type": "codex_hooks", "reqId": "r", "clientRequestId": "c",
            "request": {
                "op": "update", "instanceId": "codex",
                "updates": [{ "hookId": "codex_hook_0123456789abcdef0123456789abcdef", "enabled": false }]
            }
        }),
    ] {
        let parsed: SettingsEnvelope = serde_json::from_value(json!({ "frame": allowed }))
            .expect("settings-scoped codex_hooks frame is allowlisted");
        assert!(is_codex_hooks_frame(&parsed.frame));
    }

    for refused in [
        json!({ "type": "codex_hooks", "reqId": "r", "clientRequestId": "c", "request": { "op": "list", "cwd": "/Users/x/repo" } }),
        json!({ "type": "codex_hooks", "reqId": "r", "clientRequestId": "c", "request": { "op": "list", "threadId": "thr_1" } }),
        json!({
            "type": "codex_hooks", "reqId": "r", "clientRequestId": "c",
            "request": {
                "op": "update", "cwd": "/Users/x/repo",
                "updates": [{ "hookId": "codex_hook_0123456789abcdef0123456789abcdef", "trustedHash": "a/b" }]
            }
        }),
        json!({
            "type": "codex_hooks", "reqId": "r", "clientRequestId": "c",
            "request": {
                "op": "update", "threadId": "thr_1",
                "updates": [{ "hookId": "codex_hook_0123456789abcdef0123456789abcdef", "trustedHash": "a/b" }]
            }
        }),
    ] {
        let frame: ClientFrame = serde_json::from_value(refused.clone()).unwrap();
        assert!(skills_mcp_refusal(&frame).is_some(), "{refused}");
        assert!(
            serde_json::from_value::<SettingsEnvelope>(json!({ "frame": refused.clone() }))
                .is_err(),
            "UiSettings must refuse {refused}"
        );
    }

    // Thread-scoped frames do NOT route through UiSettings (`settings_machine` is None).
    let thread_scoped: ClientFrame = serde_json::from_value(json!({
        "type": "codex_hooks",
        "reqId": "r3",
        "clientRequestId": "c3",
        "request": { "op": "list", "threadId": "thr_1" },
        "machine": machine
    }))
    .unwrap();
    assert!(settings_machine(&thread_scoped).is_none());
    assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_UI_REMOTE_CODEX_HOOKS));
}

#[test]
fn codex_import_frames_cross_as_settings_and_only_the_import_changes_something() {
    let ids = json!(["019b7d00-0000-7000-8000-00000000000a"]);
    for (kind, field, value, mutates) in [
        ("list_codex_threads", "archived", json!(true), false),
        ("import_codex_threads", "threadIds", ids, true),
    ] {
        let own = json!({"type": kind, "reqId": "r", "clientRequestId": "c", (field): value});
        let envelope: SettingsEnvelope =
            serde_json::from_value(json!({ "frame": own })).expect("allowlisted");
        assert!(is_codex_import_frame(&envelope.frame));
        assert_eq!(is_mutating_settings_frame(&envelope.frame), mutates);
        assert!(settings_machine(&envelope.frame).is_none());

        let mut asked = own;
        asked["machine"] = json!({"nodeId": "dev-b", "name": "Mac Studio"});
        let mut asked: ClientFrame = serde_json::from_value(asked).unwrap();
        assert_eq!(settings_machine(&asked).unwrap().node_id, "dev-b");
        assert!(clear_settings_machine(&mut asked));
        assert!(settings_machine(&asked).is_none());
    }
    assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_UI_REMOTE_CODEX_IMPORT));
}

#[test]
fn sidecar_bearer_token_never_crosses_and_listing_slots_is_a_read() {
    let frame = |request: serde_json::Value| -> ClientFrame {
        serde_json::from_value(json!({
            "type": "bot_channel", "reqId": "r", "clientRequestId": "c", "request": request
        }))
        .unwrap()
    };
    let slot = json!({"slotId": "relay", "displayName": "Relay", "baseUrl": "http://127.0.0.1:4100", "enabled": true});
    let mut with_token = slot.clone();
    with_token["bearerToken"] = json!("secret-sidecar-token");
    assert!(
        credential_refusal(&frame(
            json!({"op": "upsert_sidecar_slot", "slot": with_token})
        ))
        .is_some()
    );
    assert_eq!(
        credential_refusal(&frame(json!({"op": "upsert_sidecar_slot", "slot": slot}))),
        None
    );
    assert_eq!(
        credential_refusal(&frame(json!({"op": "list_sidecar_slots"}))),
        None
    );

    assert!(!is_mutating_settings_frame(&frame(
        json!({"op": "list_sidecar_slots"})
    )));
    for op in [
        json!({"op": "reconnect_sidecar_slot", "slotId": "relay"}),
        json!({"op": "stop_and_restart_sidecar_slot", "slotId": "relay"}),
        json!({"op": "remove_sidecar_slot", "slotId": "relay"}),
    ] {
        assert!(is_mutating_settings_frame(&frame(op.clone())), "{op}");
    }
}

/// The Routines frames a window sends for another machine (#7636): own frame crosses, a two-hop one never does.
#[test]
fn routine_frames_cross_as_settings_with_thread_control_and_reads_stay_reads() {
    let interval = json!({"type": "interval", "everyMs": 3_600_000});
    for (kind, fields, mutates) in [
        ("list_scheduled_tasks", json!({}), false),
        (
            "create_scheduled_task",
            json!({"prompt": "Check CI", "schedule": interval}),
            true,
        ),
        (
            "update_scheduled_task",
            json!({"scheduledTaskId": "s1", "enabled": false}),
            true,
        ),
        (
            "delete_scheduled_task",
            json!({"scheduledTaskId": "s1"}),
            true,
        ),
        ("run_scheduled_task", json!({"scheduledTaskId": "s1"}), true),
        ("test_gate_script", json!({"scheduledTaskId": "s1"}), true),
        (
            "list_webhook_deliveries",
            json!({"scheduledTaskId": "s1"}),
            false,
        ),
        ("test_webhook_task", json!({"scheduledTaskId": "s1"}), true),
        (
            "replay_webhook_delivery",
            json!({"scheduledTaskId": "s1", "deliveryId": "d1"}),
            true,
        ),
    ] {
        let mut own = json!({"type": kind, "reqId": "r", "clientRequestId": "c"});
        for (key, value) in fields.as_object().unwrap() {
            own[key] = value.clone();
        }
        let envelope: SettingsEnvelope = serde_json::from_value(json!({ "frame": own }))
            .unwrap_or_else(|e| panic!("{kind} is allowlisted: {e}"));
        assert!(is_routines_frame(&envelope.frame), "{kind}");
        assert!(needs_thread_control(&envelope.frame), "{kind}");
        assert_eq!(
            is_mutating_settings_frame(&envelope.frame),
            mutates,
            "{kind}"
        );
        assert!(settings_machine(&envelope.frame).is_none(), "{kind}");

        let mut asked = own;
        asked["machine"] = json!({"nodeId": "dev-b", "name": "Computer B"});
        assert!(
            serde_json::from_value::<SettingsEnvelope>(json!({ "frame": asked })).is_err(),
            "{kind} never makes a second hop"
        );
        let mut asked: ClientFrame = serde_json::from_value(asked).unwrap();
        assert_eq!(settings_machine(&asked).unwrap().node_id, "dev-b", "{kind}");
        assert!(clear_settings_machine(&mut asked), "{kind}");
        assert!(settings_machine(&asked).is_none(), "{kind}");
    }
    assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_UI_REMOTE_ROUTINES));
}

/// The frames that mint a webhook secret or URL token answer with it, so they never cross.
#[test]
fn routine_frames_that_answer_a_webhook_secret_stay_on_their_machine() {
    for kind in [
        "rotate_scheduled_task_webhook_token",
        "rotate_webhook_token",
    ] {
        let own =
            json!({"type": kind, "reqId": "r", "clientRequestId": "c", "scheduledTaskId": "s1"});
        assert!(
            serde_json::from_value::<ClientFrame>(own.clone()).is_ok(),
            "{kind}"
        );
        assert!(
            serde_json::from_value::<SettingsEnvelope>(json!({ "frame": own })).is_err(),
            "{kind}"
        );
    }
}
