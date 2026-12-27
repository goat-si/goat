//! Hub-pivoted phone policy alignment & security boundary tests (Build 19 / R-19A / AND-18D).

use goat2_contracts::PhoneTrustLevel::{Owner, TemporaryWeb};
use serde_json::json;

use super::*;

fn decode(val: serde_json::Value) -> ClientFrame {
    serde_json::from_value(val.clone()).unwrap_or_else(|e| panic!("decode {val}: {e}"))
}

#[test]
fn b19_hub_pivoted_reads_allow_owner_phone_with_scope_and_block_temporary_web() {
    let machine = json!({"nodeId": "peer-hub-1", "name": "Hub Mac"});
    let id = "art_00000000000000000000000000000000";
    let shell = json!({"kind": "web", "origin": "https://app.trygoat.ai"});

    let orchestration_read_frames = [
        json!({"type": "subscribe_projects", "subId": "spr1", "machine": machine}),
        json!({"type": "subscribe_artifacts", "subId": "sa1", "machine": machine}),
        json!({"type": "artifact_list", "reqId": "al1", "clientRequestId": "c1", "machine": machine}),
        json!({"type": "artifact_get", "reqId": "ag1", "clientRequestId": "c2", "artifactId": id, "machine": machine}),
        json!({"type": "artifact_read_text", "reqId": "ar1", "clientRequestId": "c3", "artifactId": id, "machine": machine}),
        json!({"type": "artifact_render_open", "reqId": "ao1", "clientRequestId": "c4", "artifactId": id, "shell": shell, "machine": machine}),
    ];
    for raw in orchestration_read_frames {
        let frame = decode(raw.clone());
        assert_eq!(
            phone_frame_policy(&frame),
            PhoneFramePolicy::OwnerScopes(&["orchestration:read"]),
            "{raw}"
        );
        assert!(
            phone_frame_allowed_for_grant(&frame, Owner, &["orchestration:read"]),
            "owner with orchestration:read must pass: {raw}"
        );
        assert!(
            !phone_frame_allowed_for_grant(&frame, Owner, &["memory:read"]),
            "owner lacking orchestration:read must fail: {raw}"
        );
        assert!(
            !phone_frame_allowed_for_grant(&frame, TemporaryWeb, &["orchestration:read"]),
            "TemporaryWeb must never pivot across Hub: {raw}"
        );
        assert!(!temporary_web_frame_allowed(&frame), "{raw}");
    }
}

#[test]
fn b19_remote_settings_providers_and_memory_preserve_one_hop_local_ui_only_boundary() {
    let machine = json!({"nodeId": "peer-hub-1", "name": "Hub Mac"});
    let every_scope: Vec<&str> = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES.to_vec();

    // Remote settings, providers, and memory reads remain LocalUiOnly so phones connect 1-hop
    // directly to the target host instead of Hub-pivoting (enforced by remote_settings.rs and
    // remote_memory.rs).
    let remote_one_hop_only = [
        json!({"type": "subscribe_providers", "subId": "sp1", "machine": machine}),
        json!({"type": "refresh_providers", "reqId": "rp1", "clientRequestId": "cr1", "machine": machine}),
        json!({"type": "subscribe_settings", "subId": "ss1", "machine": machine}),
        json!({"type": "subscribe_memory", "subId": "sm1", "machine": machine}),
        json!({"type": "memory_list_files", "reqId": "ml1", "clientRequestId": "c1", "machine": machine}),
        json!({"type": "memory_read_file", "reqId": "mr1", "clientRequestId": "c2", "path": "USER.md", "machine": machine}),
        json!({"type": "memory_search", "reqId": "ms1", "clientRequestId": "c3", "query": "rust", "machine": machine}),
        json!({"type": "memory_external_sources", "reqId": "me1", "clientRequestId": "c4", "machine": machine}),
        json!({"type": "memory_list_history_runs", "reqId": "mh1", "clientRequestId": "c5", "limit": 5, "machine": machine}),
        json!({"type": "memory_effective_prompt", "reqId": "mp1", "clientRequestId": "c6", "machine": machine}),
    ];
    for raw in remote_one_hop_only {
        let frame = decode(raw.clone());
        assert_eq!(
            phone_frame_policy(&frame),
            PhoneFramePolicy::LocalUiOnly,
            "1-hop security boundary must stay LocalUiOnly: {raw}"
        );
        assert!(
            !phone_frame_allowed_for_grant(&frame, Owner, &every_scope),
            "owner phone must not Hub-pivot remote settings/memory: {raw}"
        );
        assert!(!temporary_web_frame_allowed(&frame), "{raw}");
    }

    // Direct 1-hop (machine: None) reads stay allowed under their respective read scopes.
    for raw in [
        json!({"type": "subscribe_providers", "subId": "sp-local"}),
        json!({"type": "refresh_providers", "reqId": "rp-local", "clientRequestId": "cr-local"}),
        json!({"type": "subscribe_settings", "subId": "ss-local"}),
    ] {
        let frame = decode(raw.clone());
        assert_eq!(
            phone_frame_policy(&frame),
            PhoneFramePolicy::Scope("orchestration:read"),
            "{raw}"
        );
    }
    for raw in [
        json!({"type": "subscribe_memory", "subId": "sm-local"}),
        json!({"type": "memory_list_files", "reqId": "ml-local", "clientRequestId": "c1"}),
        json!({"type": "memory_read_file", "reqId": "mr-local", "clientRequestId": "c2", "path": "USER.md"}),
    ] {
        let frame = decode(raw.clone());
        assert_eq!(
            phone_frame_policy(&frame),
            PhoneFramePolicy::Scope("memory:read"),
            "{raw}"
        );
    }
}

#[test]
fn b19_hub_pivoted_safe_artifacts_and_create_promote_enforce_owner_least_privilege() {
    let machine = json!({"nodeId": "peer-hub-1", "name": "Hub Mac"});
    let id = "art_00000000000000000000000000000000";

    // Hub-pivoted safe artifact mutations require Owner + orchestration:operate.
    let remote_artifact_writes = [
        json!({"type": "artifact_set_pinned", "reqId": "r1", "clientRequestId": "c1", "artifactId": id, "version": 1, "pinned": true, "machine": machine}),
        json!({"type": "artifact_delete", "reqId": "r2", "clientRequestId": "c2", "artifactId": id, "expectedVersion": 1, "machine": machine}),
        json!({"type": "artifact_rename", "reqId": "r3", "clientRequestId": "c3", "artifactId": id, "title": "Renamed", "machine": machine}),
        json!({"type": "artifact_restore", "reqId": "r4", "clientRequestId": "c4", "artifactId": id, "version": 1, "expectedVersion": 2, "machine": machine}),
        json!({"type": "artifact_update", "reqId": "r5", "clientRequestId": "c5", "artifactId": id, "expectedVersion": 1, "text": "body", "machine": machine}),
        json!({"type": "artifact_set_starred", "reqId": "r6", "clientRequestId": "c6", "artifactId": id, "starred": true, "machine": machine}),
    ];
    for raw in remote_artifact_writes {
        let frame = decode(raw.clone());
        assert_eq!(
            phone_frame_policy(&frame),
            PhoneFramePolicy::OwnerScopes(&["orchestration:operate"]),
            "{raw}"
        );
        assert!(phone_frame_allowed_for_grant(
            &frame,
            Owner,
            &["orchestration:operate"]
        ));
        assert!(!phone_frame_allowed_for_grant(
            &frame,
            Owner,
            &["orchestration:read"]
        ));
        assert!(!phone_frame_allowed_for_grant(
            &frame,
            TemporaryWeb,
            &["orchestration:operate"]
        ));
    }

    // ArtifactCreate (local & Hub-pivoted): Owner + orchestration:operate.
    for raw in [
        json!({"type": "artifact_create", "reqId": "r7", "clientRequestId": "c7", "title": "Plan", "kind": "markdown", "text": "# Hi"}),
        json!({"type": "artifact_create", "reqId": "r8", "clientRequestId": "c8", "title": "Plan", "kind": "markdown", "text": "# Hi", "machine": machine}),
    ] {
        let frame = decode(raw.clone());
        assert_eq!(
            phone_frame_policy(&frame),
            PhoneFramePolicy::OwnerScopes(&["orchestration:operate"]),
            "{raw}"
        );
        assert!(phone_frame_allowed(&frame));
        assert!(!phone_frame_allowed_for_grant(
            &frame,
            Owner,
            &["orchestration:read"]
        ));
        assert!(!temporary_web_frame_allowed(&frame));
    }

    // ArtifactPromote (local & Hub-pivoted): Owner + orchestration:operate + filesystem:read.
    for raw in [
        json!({"type": "artifact_promote", "reqId": "r9", "clientRequestId": "c9", "threadId": "thr_1", "path": "notes.md"}),
        json!({"type": "artifact_promote", "reqId": "r10", "clientRequestId": "c10", "threadId": "thr_1", "path": "notes.md", "machine": machine}),
    ] {
        let frame = decode(raw.clone());
        assert_eq!(
            phone_frame_policy(&frame),
            PhoneFramePolicy::OwnerScopes(&["orchestration:operate", "filesystem:read"]),
            "{raw}"
        );
        assert!(phone_frame_allowed(&frame));
        assert!(
            !phone_frame_allowed_for_grant(&frame, Owner, &["orchestration:operate"]),
            "promote must require filesystem:read in addition to orchestration:operate"
        );
        assert!(
            !phone_frame_allowed_for_grant(&frame, Owner, &["filesystem:read"]),
            "promote must require orchestration:operate in addition to filesystem:read"
        );
        assert!(!temporary_web_frame_allowed(&frame));
    }
}

#[test]
fn b19_security_critical_host_local_mutations_remain_strictly_local_ui_only() {
    let machine = json!({"nodeId": "peer-hub-1", "name": "Hub Mac"});
    let id = "art_00000000000000000000000000000000";
    let every_scope: Vec<&str> = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES.to_vec();

    let strictly_denied = [
        // ArtifactSaveToWorkspace writes host disk directly
        json!({"type": "artifact_save_to_workspace", "reqId": "r1", "clientRequestId": "c1", "artifactId": id, "threadId": "t1", "path": "out.md"}),
        json!({"type": "artifact_save_to_workspace", "reqId": "r2", "clientRequestId": "c2", "artifactId": id, "threadId": "t1", "path": "out.md", "machine": machine}),
        // Provider auth & install
        json!({"type": "provider_auth_start", "reqId": "r3", "clientRequestId": "c3", "instanceId": "codex", "methodId": "oauth"}),
        json!({"type": "provider_auth_logout", "reqId": "r4", "clientRequestId": "c4", "instanceId": "codex"}),
        json!({"type": "provider_install_start", "reqId": "r5", "clientRequestId": "c5", "instanceId": "codex"}),
        json!({"type": "provider_install_remove", "reqId": "r6", "clientRequestId": "c6", "instanceId": "codex"}),
        // Computer use resume/revoke & storage cleanup & git delete branch
        json!({"type": "resume_computer_use", "reqId": "r7", "clientRequestId": "c7"}),
        json!({"type": "revoke_computer_use_app", "reqId": "r8", "clientRequestId": "c8", "threadId": "t1", "app": "com.apple.Safari"}),
        json!({"type": "run_storage_cleanup", "reqId": "r9", "clientRequestId": "c9"}),
        json!({"type": "subscribe_storage_cleanup", "subId": "sc1"}),
        json!({"type": "git_delete_branch", "reqId": "r10", "clientRequestId": "c10", "cwd": "/repo", "branch": "feat/x"}),
        // Remote memory writes & remote MCP apps stay LocalUiOnly
        json!({"type": "memory_write_file", "reqId": "r11", "clientRequestId": "c11", "path": "USER.md", "content": "hi", "machine": machine}),
        json!({"type": "memory_forget", "reqId": "r12", "clientRequestId": "c12", "sentence": "hi", "machine": machine}),
        json!({"type": "memory_remove_file", "reqId": "r13", "clientRequestId": "c13", "path": "USER.md", "machine": machine}),
        json!({"type": "mcp_app_request", "reqId": "r14", "clientRequestId": "c14", "threadId": "t1", "itemId": "i1", "request": {"op": "call_tool", "name": "n", "arguments": {}}, "machine": machine}),
        // Cloud agents of another machine: a phone reaches that machine itself (1-hop)
        json!({"type": "cloud_agent", "reqId": "r17", "clientRequestId": "c17", "request": {"kind": "overview"}, "machine": machine}),
        // DeviceSettings stays LocalUiOnly on WS (phone device preview uses fenced HTTP/WS routes)
        json!({"type": "device_settings", "reqId": "r15", "clientRequestId": "c15", "request": {"kind": "state"}}),
        json!({"type": "device_settings", "reqId": "r16", "clientRequestId": "c16", "request": {"kind": "phoneInput", "deviceId": "SIM-1", "input": {"type": "releaseHid"}}}),
    ];

    for raw in strictly_denied {
        let frame = decode(raw.clone());
        assert_eq!(
            phone_frame_policy(&frame),
            PhoneFramePolicy::LocalUiOnly,
            "must stay LocalUiOnly: {raw}"
        );
        assert!(
            !phone_frame_allowed_for_grant(&frame, Owner, &every_scope),
            "must be denied for Owner: {raw}"
        );
        assert!(!temporary_web_frame_allowed(&frame), "{raw}");
    }
}

#[test]
fn cloud_agents_need_an_owner_phone_and_the_scope_of_each_step() {
    let spawn = json!({"kind": "spawn", "input": {"providerId": "devinCloud", "prompt": "p"}});
    let preflight =
        json!({"kind": "preflight", "input": {"providerId": "devinCloud", "repos": [{}]}});
    for (request, scope) in [
        (json!({"kind": "overview"}), "orchestration:read"),
        (preflight, "orchestration:read"),
        (json!({"kind": "sessions"}), "orchestration:read"),
        (json!({"kind": "session", "id": "s"}), "orchestration:read"),
        (
            json!({"kind": "invalidatePreflight", "reason": "refresh"}),
            "orchestration:operate",
        ),
        (spawn, "orchestration:operate"),
        (
            json!({"kind": "control", "id": "s", "control": {"kind": "stop"}}),
            "orchestration:operate",
        ),
    ] {
        let frame = decode(
            json!({"type": "cloud_agent", "reqId": "r", "clientRequestId": "c", "request": request}),
        );
        assert!(
            phone_frame_allowed_for_grant(&frame, Owner, &[scope]),
            "{request}"
        );
        let others: Vec<&str> = (goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES.iter().copied())
            .filter(|other| *other != scope)
            .collect();
        assert!(
            !phone_frame_allowed_for_grant(&frame, Owner, &others),
            "{request}"
        );
        assert!(!temporary_web_frame_allowed(&frame), "{request}");
    }
}

/// Servers of projects: everything the window can do from an owner phone, nothing from a temporary web session.
#[test]
fn project_servers_need_an_owner_phone_with_the_scopes_of_each_command() {
    const READ: &[&str] = &["orchestration:read"];
    const OPERATE: &[&str] = &["orchestration:operate"];
    const KEEP: &[&str] = &["orchestration:operate", "settings:write"];
    let action = |action: &str| json!({"type": "project_server_action", "serverId": "srv_1", "action": action});
    let keep = |keep: bool| json!({"type": "project_server_set_keep_running", "serverId": "srv_1", "keepRunning": keep});
    for (mut raw, required) in [
        (json!({"type": "project_server_list"}), READ),
        (
            json!({"type": "project_server_list", "projectId": "prj_1"}),
            READ,
        ),
        (
            json!({"type": "project_server_logs", "serverId": "srv_1"}),
            READ,
        ),
        (action("open"), OPERATE),
        (action("restart"), OPERATE),
        (action("stop"), OPERATE),
        (action("remove"), OPERATE),
        (json!({"type": "project_server_stop_all"}), OPERATE),
        (
            json!({"type": "project_server_stop_all", "projectId": "prj_1"}),
            OPERATE,
        ),
        (keep(true), KEEP),
        (keep(false), KEEP),
    ] {
        raw["reqId"] = json!("r");
        raw["clientRequestId"] = json!("c");
        let frame = decode(raw.clone());
        assert_eq!(
            phone_frame_policy(&frame),
            PhoneFramePolicy::OwnerScopes(required),
            "{raw}"
        );
        assert!(
            phone_frame_allowed_for_grant(&frame, Owner, required),
            "{raw}"
        );
        for missing in required {
            let others: Vec<&str> = (goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES.iter().copied())
                .filter(|scope| scope != missing)
                .collect();
            assert!(
                !phone_frame_allowed_for_grant(&frame, Owner, &others),
                "{raw} without {missing}"
            );
        }
        let every = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES;
        assert!(
            !phone_frame_allowed_for_grant(&frame, TemporaryWeb, every),
            "{raw}"
        );
        assert!(!temporary_web_frame_allowed(&frame), "{raw}");
    }
}
