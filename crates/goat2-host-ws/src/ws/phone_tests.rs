//! Phone router tests.
use super::*;
use serde_json::json;

#[test]
fn stall_stop_has_the_same_phone_scope_as_wait() {
    for kind in ["work_stall_wait", "work_stall_stop"] {
        let frame: ClientFrame = serde_json::from_value(json!({
            "type": kind, "reqId": "r", "clientRequestId": "c", "threadId": "t",
            "runId": "run", "lastActivityAt": "2027-01-15T08:00:00.000Z"
        }))
        .unwrap();
        assert!(phone_frame_allowed_for_scopes(
            &frame,
            &["orchestration:operate"]
        ));
        assert!(!phone_frame_allowed_for_scopes(
            &frame,
            &["orchestration:read"]
        ));
    }
}

use crate::speech::{
    AccelerationPreference, AccelerationStateMachine, ActiveAccelerator, SpeechBackend,
    SpeechBackendError, SpeechSessionConfig,
};

#[test]
fn phone_hello_serializes_with_exact_wire_rules() {
    let frame = HostFrame::PhoneHello {
        push: None,
        hello: phone_mesh_hello(),
        environment_id: "mac-studio-1".into(),
        label: "Mac Studio".into(),
        phone_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        trust_level: Some(goat2_contracts::PhoneTrustLevel::Owner),
        scopes: Some(crate::phones::default_owner_scopes()),
    };
    let value = serde_json::to_value(&frame).expect("PhoneHello must serialize");
    assert!(value.get("push").is_none());
    let mut configured = frame.clone();
    if let HostFrame::PhoneHello { push, .. } = &mut configured {
        *push = Some(goat2_contracts::PhonePushTarget {
            base_url: "https://push.example".into(),
            account_id: "account".into(),
        });
    }
    assert_eq!(
        serde_json::to_value(configured).unwrap()["push"],
        json!({
            "baseUrl": "https://push.example", "accountId": "account"
        })
    );
    assert_eq!(value["type"], "phone_hello");
    assert_eq!(value["environmentId"], "mac-studio-1");
    assert_eq!(value["label"], "Mac Studio");
    assert_eq!(value["phoneId"], "aaaaaaaaaaaaaaaaaaaaaaaaaa");
    assert_eq!(value["trustLevel"], "owner");
    assert!(
        value["scopes"]
            .as_array()
            .is_some_and(|a| a.len() == goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES.len())
    );
    assert_eq!(value["hello"]["protocolVersion"], PHONE_PROTOCOL);
    assert_eq!(value["hello"]["minProtocolVersion"], PHONE_MIN_PROTOCOL);
    assert_eq!(value["hello"]["capabilities"], json!([]));
    assert_eq!(
        value["hello"]["hostVersion"],
        goat2_host_kit::build_info::version()
    );

    let decoded: HostFrame =
        serde_json::from_value(value).expect("PhoneHello must round-trip cleanly");
    assert_eq!(decoded, frame);
}

#[test]
fn phone_hello_lists_push_only_when_the_host_serves_it() {
    // on every phone hello, whatever the host serves beside them
    let pages = [
        goat2_contracts::LAUNCH_PAGES_CAPABILITY,
        goat2_contracts::CROSS_MACHINE_LAUNCH_PAGES_CAPABILITY,
        goat2_contracts::DESCENDANT_PAGES_CAPABILITY,
        goat2_contracts::FLEET_THREAD_PAGES_CAPABILITY,
        goat2_contracts::ARCHIVED_PAGES_CAPABILITY,
        goat2_contracts::ZERO_IDLE_BOOTSTRAP_CAPABILITY,
    ];
    let services = PhoneServices::default();
    for push in [false, true] {
        let caps = phone_hello_for(&services, push, false).capabilities;
        assert_eq!(
            caps.iter().any(|c| c == goat2_contracts::PUSH_CAPABILITY),
            push,
            "{caps:?}"
        );
        for page in pages {
            assert!(caps.iter().any(|c| c == page), "{page} in {caps:?}");
        }
        let base = phone_mesh_hello_for(&services).capabilities;
        assert_eq!(
            caps.len(),
            base.len() + usize::from(push) + pages.len(),
            "nothing else changes"
        );
    }
}

#[test]
fn phone_hello_offers_project_moves_exactly_when_the_host_serves_them() {
    use super::live_view::{PHONE_CAP_PROJECT_MOVE, project_move_capability};
    let served = project_move_capability(&["effective_cwd/1", PHONE_CAP_PROJECT_MOVE]);
    assert_eq!(served.as_deref(), Some(PHONE_CAP_PROJECT_MOVE));
    assert_eq!(project_move_capability(&["effective_cwd/1"]), None);

    let caps = phone_mesh_hello_for(&PhoneServices::default()).capabilities;
    assert_eq!(
        caps.iter().any(|c| c == PHONE_CAP_PROJECT_MOVE),
        crate::ws::peer::MESH_CAPABILITIES.contains(&PHONE_CAP_PROJECT_MOVE)
    );
    assert!(phone_mesh_hello().capabilities.is_empty());
}

#[test]
fn phone_hello_lists_slack_channel_only_when_the_host_serves_slack() {
    let services = PhoneServices::default();
    for slack in [false, true] {
        let caps = phone_hello_for(&services, false, slack).capabilities;
        assert_eq!(
            caps.iter().any(|c| c == PHONE_CAP_SLACK_CHANNEL),
            slack,
            "{caps:?}"
        );
    }
}

/// A paired phone runs the Slack settings ops that carry no token; `configure` (write-only
/// `xapp-`/`xoxb-` tokens) and `disconnect` stay on this computer for every pairing.
#[test]
fn phone_slack_channel_ops_allow_only_the_token_free_ones() {
    let frame = |request: serde_json::Value| -> ClientFrame {
        serde_json::from_value(json!({
            "type": "slack_channel",
            "reqId": "r",
            "clientRequestId": "c",
            "request": request,
        }))
        .unwrap()
    };
    let allowed = [
        (json!({ "op": "get_settings" }), "orchestration:read"),
        (json!({ "op": "list_channels" }), "orchestration:read"),
        (
            json!({ "op": "list_channels", "connectionId": "slack-default" }),
            "orchestration:read",
        ),
        (
            json!({ "op": "test_ping", "connectionId": "slack-default" }),
            "settings:write",
        ),
        (
            json!({ "op": "reconnect", "connectionId": "slack-default" }),
            "settings:write",
        ),
        (
            json!({ "op": "issue_link_code", "connectionId": "slack-default" }),
            "settings:write",
        ),
        (
            json!({ "op": "unlink_user", "connectionId": "slack-default", "slackUserId": "U1" }),
            "settings:write",
        ),
    ];
    for (request, scope) in allowed {
        let frame = frame(request.clone());
        assert!(phone_frame_allowed(&frame), "{request}");
        assert!(
            phone_frame_allowed_for_scopes(&frame, &[scope]),
            "{request}"
        );
        assert!(
            !phone_frame_allowed_for_scopes(&frame, &["memory:read"]),
            "{request} needs {scope}"
        );
    }
    let search =
        frame(json!({"op":"set_search_token", "connectionId":"slack-default", "teamId":"T1"}));
    let configure = frame(json!({
        "op": "configure",
        "enabled": true,
        "authMode": "linked",
        "unlinkedRuntimeModeCeiling": "approval-required",
        "channelScope": "all",
        "credentials": {
            "appToken": concat!("xap", "p-1-A0TEST-1234567890-abcdef"),
            "botToken": concat!("xox", "b-1234567890-1234567890123-Secret"),
        },
    }));
    let disconnect = frame(json!({ "op": "disconnect", "connectionId": "slack-default" }));
    let every_scope: Vec<&str> = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES.to_vec();
    for denied in [&configure, &search, &disconnect] {
        assert_eq!(phone_frame_policy(denied), PhoneFramePolicy::LocalUiOnly);
        assert!(!phone_frame_allowed_for_scopes(denied, &every_scope));
    }
}

/// Exhaustive paired-phone policy checks for every `BotChannelOp` variant + remote machine denial.
#[test]
fn phone_bot_channel_ops_enforce_read_write_and_local_ui_only() {
    let frame = |request: serde_json::Value, machine: Option<serde_json::Value>| -> ClientFrame {
        let mut val = json!({
            "type": "bot_channel",
            "reqId": "r",
            "clientRequestId": "c",
            "request": request,
        });
        if let Some(m) = machine {
            val["machine"] = m;
        }
        serde_json::from_value(val).unwrap()
    };

    let scoped = [
        (json!({ "op": "list_connections" }), "orchestration:read"),
        (
            json!({ "op": "get_connection", "platform": "discord", "connectionId": "d1" }),
            "orchestration:read",
        ),
        (
            json!({ "op": "list_scopes", "platform": "telegram", "connectionId": "t1" }),
            "orchestration:read",
        ),
        (
            json!({ "op": "start_oauth", "platform": "slack" }),
            "settings:write",
        ),
        (
            json!({ "op": "complete_oauth", "platform": "discord", "state": "s", "handoffCode": "h" }),
            "settings:write",
        ),
        (
            json!({ "op": "test_ping", "platform": "telegram", "connectionId": "t1" }),
            "settings:write",
        ),
        (
            json!({ "op": "reconnect", "platform": "discord", "connectionId": "d1" }),
            "settings:write",
        ),
        (
            json!({ "op": "issue_link_code", "platform": "telegram", "connectionId": "t1" }),
            "settings:write",
        ),
        (
            json!({ "op": "unlink_user", "platform": "discord", "connectionId": "d1", "externalUserId": "u1" }),
            "settings:write",
        ),
        (
            json!({ "op": "update_routing", "platform": "slack", "connectionId": "s1", "enabled": true }),
            "settings:write",
        ),
        (
            json!({
                "op": "configure_byob",
                "platform": "discord",
                "enabled": true,
                "credentials": { "botToken": "secret-bot-token" }
            }),
            "settings:write",
        ),
        (json!({ "op": "list_sidecar_slots" }), "orchestration:read"),
        (
            json!({ "op": "reconnect_sidecar_slot", "slotId": "relay-1" }),
            "settings:write",
        ),
    ];
    let every_scope: Vec<&str> = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES.to_vec();
    for (request, scope) in scoped {
        let local = frame(request.clone(), None);
        assert_eq!(phone_frame_policy(&local), PhoneFramePolicy::Scope(scope));
        assert!(phone_frame_allowed(&local), "{request}");
        assert!(
            phone_frame_allowed_for_scopes(&local, &[scope]),
            "{request}"
        );
        assert!(
            !phone_frame_allowed_for_scopes(&local, &["memory:read"]),
            "{request} must require {scope}"
        );

        let remote = frame(
            request.clone(),
            Some(json!({"nodeId": "peer-1", "name": "Peer"})),
        );
        assert_eq!(phone_frame_policy(&remote), PhoneFramePolicy::LocalUiOnly);
        assert!(!phone_frame_allowed_for_scopes(&remote, &every_scope));
    }

    for local_only in [
        json!({ "op": "disconnect", "platform": "telegram", "connectionId": "t1" }),
        json!({ "op": "remove_connection", "platform": "slack", "connectionId": "s1" }),
        // Carries the write-only bearer token.
        json!({
            "op": "upsert_sidecar_slot",
            "slot": {
                "slotId": "relay-1",
                "displayName": "Relay",
                "baseUrl": "http://127.0.0.1:4100",
                "enabled": true,
                "bearerToken": "secret-sidecar-token"
            }
        }),
        // Sends POST /shutdown to the sidecar.
        json!({ "op": "stop_and_restart_sidecar_slot", "slotId": "relay-1" }),
        json!({ "op": "remove_sidecar_slot", "slotId": "relay-1" }),
    ] {
        let denied = frame(local_only.clone(), None);
        assert_eq!(phone_frame_policy(&denied), PhoneFramePolicy::LocalUiOnly);
        assert!(!phone_frame_allowed_for_scopes(&denied, &every_scope));
        let remote = frame(
            local_only,
            Some(json!({"nodeId": "peer-1", "name": "Peer"})),
        );
        assert_eq!(phone_frame_policy(&remote), PhoneFramePolicy::LocalUiOnly);
    }
}

/// GitHub App sign-in writes this host's forge credentials: never from a phone (forge lane L2).
#[test]
fn github_app_sign_in_is_local_ui_only() {
    let every_scope: Vec<&str> = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES.to_vec();
    for value in [
        json!({"type":"forge_github_app","reqId":"r","clientRequestId":"c","action":"status"}),
        json!({"type":"forge_github_app","reqId":"r","clientRequestId":"c","action":"start","host":"github.com"}),
        json!({"type":"forge_github_app","reqId":"r","clientRequestId":"c","action":"signOut","host":"github.com"}),
    ] {
        let frame: ClientFrame = serde_json::from_value(value).unwrap();
        assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
        assert!(!phone_frame_allowed_for_scopes(&frame, &every_scope));
    }
}

#[test]
fn phone_fleet_update_check_is_local_read_only() {
    let frame = |value| serde_json::from_value::<ClientFrame>(value).unwrap();
    let local = frame(
        json!({"type":"fleet_update_check","reqId":"r","clientRequestId":"c","hosts":["local"]}),
    );
    assert!(phone_frame_allowed_for_scopes(
        &local,
        &["orchestration:read"]
    ));
    for hosts in [json!(["remote"]), json!([]), json!(["local", "remote"])] {
        let denied = frame(
            json!({"type":"fleet_update_check","reqId":"r","clientRequestId":"c","hosts":hosts}),
        );
        assert!(!phone_frame_allowed_for_scopes(
            &denied,
            &["orchestration:read"]
        ));
    }
    let omitted = frame(json!({"type":"fleet_update_check","reqId":"r","clientRequestId":"c"}));
    assert!(!phone_frame_allowed_for_scopes(
        &omitted,
        &["orchestration:read"]
    ));
    let apply = frame(json!({"type":"fleet_update_apply","reqId":"r","clientRequestId":"c"}));
    assert!(!phone_frame_allowed_for_scopes(
        &apply,
        goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES
    ));
}

/// Hub-pivoted `subscribe_projects` requires Owner + `orchestration:read` (TemporaryWeb denied),
/// while a remote thread's `mcp_app_request` stays strictly `LocalUiOnly`.
#[test]
fn a_paired_phone_never_reaches_another_machine_s_projects_or_app_views() {
    let every_scope: Vec<&str> = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES.to_vec();
    let machine = json!({"nodeId": "mbp-hub", "name": "Hub"});
    let local_proj: ClientFrame =
        serde_json::from_value(json!({"type": "subscribe_projects", "subId": "p1"})).unwrap();
    assert!(phone_frame_allowed_for_scopes(&local_proj, &every_scope));
    let remote_proj: ClientFrame = serde_json::from_value(
        json!({"type": "subscribe_projects", "subId": "p1", "machine": machine}),
    )
    .unwrap();
    assert_eq!(
        phone_frame_policy(&remote_proj),
        PhoneFramePolicy::OwnerScopes(&["orchestration:read"])
    );
    assert!(phone_frame_allowed_for_scopes(&remote_proj, &every_scope));
    assert!(!temporary_web_frame_allowed(&remote_proj));

    let local_app = json!({"type": "mcp_app_request", "reqId": "r", "clientRequestId": "c", "threadId": "t",
        "itemId": "i", "request": {"op": "call_tool", "name": "n", "arguments": {}}});
    let local_app_frame: ClientFrame = serde_json::from_value(local_app.clone()).unwrap();
    assert!(phone_frame_allowed_for_scopes(
        &local_app_frame,
        &every_scope
    ));
    let mut remote_app = local_app;
    remote_app["machine"] = machine;
    let remote_app_frame: ClientFrame = serde_json::from_value(remote_app).unwrap();
    assert_eq!(
        phone_frame_policy(&remote_app_frame),
        PhoneFramePolicy::LocalUiOnly
    );
    assert!(!phone_frame_allowed_for_scopes(
        &remote_app_frame,
        &every_scope
    ));
}

#[test]
fn a_paired_phone_never_approves_a_worktree_script() {
    let approve: ClientFrame = serde_json::from_value(json!({
        "type": "approve_worktree_script", "reqId": "r", "clientRequestId": "c",
        "threadId": "t", "expectedRunId": "prep-1", "expectedDigest": "a".repeat(64),
    }))
    .unwrap();
    let every_scope: Vec<&str> = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES.to_vec();
    assert_eq!(phone_frame_policy(&approve), PhoneFramePolicy::LocalUiOnly);
    assert!(!phone_frame_allowed_for_scopes(&approve, &every_scope));
    // Nor for a thread on another machine: a desktop forwards it to an owner-trusted peer
    // (ui_thread_control.worktree_scripts/1), a phone never pivots through a host to approve.
    let remote: ClientFrame = serde_json::from_value(json!({
        "type": "approve_worktree_script", "reqId": "r", "clientRequestId": "c",
        "threadId": "t", "machine": {"nodeId": "mbp-hub", "name": "Hub"},
        "expectedRunId": "prep-1", "expectedDigest": "a".repeat(64),
    }))
    .unwrap();
    assert_eq!(phone_frame_policy(&remote), PhoneFramePolicy::LocalUiOnly);
    assert!(!phone_frame_allowed_for_scopes(&remote, &every_scope));
}

#[test]
fn artifact_reads_on_this_host_need_orchestration_read_and_everything_else_is_local_ui_only() {
    // ART-UX (owner 2026-12-08): a phone or the owner's hosted web views this host's artifacts.
    let id = "art_00000000000000000000000000000000";
    let shell = json!({"kind":"web","origin":"https://app.trygoat.ai"});
    let reads = [
        json!({"type":"artifact_list"}),
        json!({"type":"artifact_get","artifactId":id}),
        json!({"type":"artifact_read_text","artifactId":id}),
        json!({"type":"artifact_render_open","artifactId":id,"shell":shell}),
        json!({"type":"artifact_query","view":"all"}),
        json!({"type":"artifact_facets"}),
        json!({"type":"artifact_previews","versionIds":["artv_00000000000000000000000000000000"]}),
    ];
    let frame = |mut sample: serde_json::Value| {
        sample["reqId"] = json!("r");
        sample["clientRequestId"] = json!("c");
        serde_json::from_value::<ClientFrame>(sample).unwrap()
    };
    for sample in reads.clone() {
        let read = frame(sample.clone());
        assert_eq!(
            phone_frame_policy(&read),
            PhoneFramePolicy::Scope("orchestration:read"),
            "{sample}"
        );
        assert!(
            phone_frame_allowed_for_scopes(&read, &["orchestration:read"]),
            "{sample}"
        );
        assert!(
            !phone_frame_allowed_for_scopes(&read, &["memory:read"]),
            "{sample}"
        );
        // Hub-pivoted artifact reads require Owner + orchestration:read (TemporaryWeb blocked).
        let mut remote = sample.clone();
        remote["machine"] = json!({"nodeId":"peer","name":"Peer"});
        let remote_read = frame(remote);
        assert_eq!(
            phone_frame_policy(&remote_read),
            PhoneFramePolicy::OwnerScopes(&["orchestration:read"]),
            "{sample}"
        );
        assert!(!temporary_web_frame_allowed(&remote_read));
    }
    // A pin is a retention write: operate scope on this host, Owner + operate when Hub-pivoted.
    let pin = json!({"type":"artifact_set_pinned","artifactId":id,"version":1,"pinned":true});
    let local_pin = frame(pin.clone());
    assert_eq!(
        phone_frame_policy(&local_pin),
        PhoneFramePolicy::Scope("orchestration:operate")
    );
    assert!(!phone_frame_allowed_for_scopes(
        &local_pin,
        &["orchestration:read"]
    ));
    assert!(phone_frame_allowed_for_scopes(
        &local_pin,
        &["orchestration:operate"]
    ));
    let mut remote_pin = pin;
    remote_pin["machine"] = json!({"nodeId":"peer","name":"Peer"});
    let remote_pin_frame = frame(remote_pin);
    assert_eq!(
        phone_frame_policy(&remote_pin_frame),
        PhoneFramePolicy::OwnerScopes(&["orchestration:operate"])
    );
    assert!(!temporary_web_frame_allowed(&remote_pin_frame));
    // ArtifactCreate requires Owner + operate; ArtifactPromote requires Owner + operate + fs:read;
    // ArtifactSaveToWorkspace writes host disk and stays strictly LocalUiOnly.
    assert_eq!(
        phone_frame_policy(&frame(
            json!({"type":"artifact_create","title":"a","kind":"html","text":"a"})
        )),
        PhoneFramePolicy::OwnerScopes(&["orchestration:operate"])
    );
    assert_eq!(
        phone_frame_policy(&frame(
            json!({"type":"artifact_promote","threadId":"t","path":"a"})
        )),
        PhoneFramePolicy::OwnerScopes(&["orchestration:operate", "filesystem:read"])
    );
    assert_eq!(
        phone_frame_policy(&frame(
            json!({"type":"artifact_save_to_workspace","artifactId":id,"threadId":"t","path":"a"})
        )),
        PhoneFramePolicy::LocalUiOnly
    );
    assert_eq!(
        phone_frame_policy(&frame(
            json!({"type":"artifact_share","artifactId":id,"action":{"op":"list"}})
        )),
        PhoneFramePolicy::LocalUiOnly
    );
    let remote_save = frame(
        json!({"type":"artifact_save_to_workspace","artifactId":id,"threadId":"t","path":"a","machine":{"nodeId":"peer","name":"Peer"}}),
    );
    assert_eq!(
        phone_frame_policy(&remote_save),
        PhoneFramePolicy::LocalUiOnly
    );
    for sample in [
        json!({"type":"artifact_delete","artifactId":id,"expectedVersion":1}),
        json!({"type":"artifact_rename","artifactId":id,"title":"new"}),
        json!({"type":"artifact_restore","artifactId":id,"version":1,"expectedVersion":1}),
        json!({"type":"artifact_update","artifactId":id,"expectedVersion":1,"text":"new"}),
        json!({"type":"artifact_set_starred","artifactId":id,"starred":true}),
        json!({"type":"artifact_set_archived","artifactId":id,"archived":true}),
        json!({"type":"artifact_set_purpose","artifactId":id,"purpose":null}),
        json!({"type":"artifact_mark_opened","artifactId":id}),
    ] {
        let local = frame(sample.clone());
        assert_eq!(
            phone_frame_policy(&local),
            PhoneFramePolicy::Scope("orchestration:operate"),
            "{sample}"
        );
        assert!(phone_frame_allowed_for_scopes(
            &local,
            &["orchestration:operate"]
        ));
        assert!(!phone_frame_allowed_for_scopes(
            &local,
            &["orchestration:read"]
        ));
        let mut remote = sample;
        remote["machine"] = json!({"nodeId":"peer","name":"Peer"});
        let remote_frame = frame(remote);
        assert_eq!(
            phone_frame_policy(&remote_frame),
            PhoneFramePolicy::OwnerScopes(&["orchestration:operate"])
        );
        assert!(!temporary_web_frame_allowed(&remote_frame));
    }
    let feed: ClientFrame =
        serde_json::from_value(json!({"type":"subscribe_artifacts","subId":"a"})).unwrap();
    assert_eq!(
        phone_frame_policy(&feed),
        PhoneFramePolicy::Scope("orchestration:read")
    );
    let remote_feed: ClientFrame = serde_json::from_value(
        json!({"type":"subscribe_artifacts","subId":"a","machine":{"nodeId":"peer","name":"Peer"}}),
    )
    .unwrap();
    assert_eq!(
        phone_frame_policy(&remote_feed),
        PhoneFramePolicy::OwnerScopes(&["orchestration:read"])
    );
    assert!(!temporary_web_frame_allowed(&remote_feed));
}

#[test]
fn phone_frame_policy_enforces_required_scopes_for_narrowed_pairings() {
    let checkout: ClientFrame = serde_json::from_value(json!({"type":"git_prepare_pull_request_thread", "reqId":"r", "clientRequestId":"c", "cwd":"/repo", "reference":"7", "mode":"local"})).unwrap();
    assert!(phone_frame_allowed_for_scopes(
        &checkout,
        &["source-control:write"]
    ));
    assert!(!phone_frame_allowed_for_scopes(
        &checkout,
        &["orchestration:read"]
    ));
    let with_thread: ClientFrame = serde_json::from_value(json!({"type":"git_prepare_pull_request_thread", "reqId":"r", "clientRequestId":"c", "cwd":"/repo", "reference":"7", "mode":"worktree", "threadId":"t"})).unwrap();
    assert!(!phone_frame_allowed_for_scopes(
        &with_thread,
        &["source-control:write"]
    ));
    assert!(!phone_frame_allowed_for_scopes(
        &with_thread,
        &["orchestration:operate"]
    ));
    assert!(phone_frame_allowed_for_scopes(
        &with_thread,
        &["source-control:write", "orchestration:operate"]
    ));
    for (mode, thread) in [("local", Some("t")), ("worktree", None)] {
        let mut value = json!({"type":"git_prepare_pull_request_thread", "reqId":"r", "clientRequestId":"c", "cwd":"/repo", "reference":"7", "mode":mode});
        if let Some(id) = thread {
            value["threadId"] = id.into();
        }
        let frame: ClientFrame = serde_json::from_value(value).unwrap();
        assert!(phone_frame_allowed_for_scopes(
            &frame,
            &["source-control:write"]
        ));
    }
    for kind in [
        "pull_request_check_log",
        "pull_request_timeline",
        "pull_request_viewed_files",
        "pull_request_diff",
        "pull_request_diff_file_contents",
        "pull_request_linked_threads",
    ] {
        let mut value = json!({"type":kind,"reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"owner/repo","number":1}});
        if kind == "pull_request_check_log" {
            value["checkUrl"] = "https://github.com/owner/repo/actions/runs/1".into();
        }
        if kind == "pull_request_diff_file_contents" {
            value["changeType"] = "change".into();
            value["oldPath"] = "a".into();
            value["newPath"] = "a".into();
        }
        let frame: ClientFrame = serde_json::from_value(value).unwrap();
        assert!(phone_frame_allowed_for_scopes(
            &frame,
            &["orchestration:read"]
        ));
        assert!(!phone_frame_allowed_for_scopes(
            &frame,
            &["orchestration:operate"]
        ));
    }
    for (kind, input) in [
        ("pull_request_run_action", json!({"action":"close"})),
        ("pull_request_update", json!({"title":"new"})),
        ("pull_request_comment", json!({"body":"hello"})),
        (
            "pull_request_update_comment",
            json!({"commentId":"c","kind":"issue-comment","body":"hello"}),
        ),
        (
            "pull_request_submit_review",
            json!({"verdict":"comment","body":"hello","comments":[]}),
        ),
        (
            "pull_request_reply_thread",
            json!({"threadId":"t","body":"hello"}),
        ),
        (
            "pull_request_set_thread_resolution",
            json!({"threadId":"t","resolved":true}),
        ),
        (
            "pull_request_set_reaction",
            json!({"content":"thumbs-up","reacted":true}),
        ),
        (
            "pull_request_set_file_viewed",
            json!({"path":"src/a", "viewed":true}),
        ),
        (
            "pull_request_request_reviewers",
            json!({"reviewers":[],"requested":true}),
        ),
        (
            "pull_request_set_labels",
            json!({"labels":[],"applied":true}),
        ),
        (
            "pull_request_set_assignees",
            json!({"assignees":["alice"],"assigned":true}),
        ),
        ("pull_request_set_milestone", json!({"milestone":null})),
    ] {
        let frame:ClientFrame=serde_json::from_value(json!({"type":kind,"reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"owner/repo","number":1},"input":input})).unwrap();
        assert!(
            phone_frame_allowed_for_scopes(&frame, &["source-control:write"]),
            "{kind}"
        );
        assert!(
            !phone_frame_allowed_for_scopes(&frame, &["orchestration:read"]),
            "{kind}"
        );
    }
    for (kind, input) in [
        ("pull_request_reviewer_candidates", Some(json!({}))),
        ("pull_request_label_candidates", Some(json!({}))),
        ("pull_request_milestone_candidates", Some(json!({}))),
        (
            "pull_request_assignee_candidates",
            Some(json!({"query":"alice"})),
        ),
        ("pull_request_capabilities", None),
    ] {
        let mut raw = json!({"type":kind,"reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"owner/repo","number":1}});
        if let Some(input) = input {
            raw["input"] = input;
        }
        let frame: ClientFrame = serde_json::from_value(raw).unwrap();
        assert!(
            phone_frame_allowed_for_scopes(&frame, &["orchestration:read"]),
            "{kind}"
        );
        assert!(
            !phone_frame_allowed_for_scopes(&frame, &["source-control:write"]),
            "{kind}"
        );
    }
    let pull: ClientFrame = serde_json::from_value(json!({
        "type": "git_pull", "reqId": "pull", "clientRequestId": "pull",
        "cwd": "/repo", "cwdOnlyIntent": "project"
    }))
    .unwrap();
    assert!(!phone_frame_allowed_for_scopes(
        &pull,
        &["orchestration:read", "filesystem:read"]
    ));
    assert!(phone_frame_allowed_for_scopes(
        &pull,
        &["source-control:write"]
    ));
    let browse: ClientFrame = serde_json::from_value(json!({
        "type": "browse_directory",
        "reqId": "r1",
        "clientRequestId": "c1",
        "partialPath": "/tmp/"
    }))
    .unwrap();
    let cards: ClientFrame =
        serde_json::from_value(json!({"type": "subscribe_cards", "subId": "s1"})).unwrap();
    let rescan: ClientFrame = serde_json::from_value(json!({
        "type": "rescan_global_skills",
        "reqId": "r2",
        "clientRequestId": "c2"
    }))
    .unwrap();
    let pong: ClientFrame =
        serde_json::from_value(json!({"type": "pong", "at": "2026-12-03T00:00:00Z"})).unwrap();
    let rebind: ClientFrame = serde_json::from_value(json!({"type":"change_thread_workspace", "reqId":"r3", "clientRequestId":"c3", "threadId":"t", "workspaceStrategy":{"type":"existing_worktree", "worktreePath":"/sibling", "branch":"feature"}})).unwrap();
    assert!(!phone_frame_allowed_for_scopes(
        &rebind,
        &["orchestration:operate"]
    ));
    assert!(phone_frame_allowed_for_scopes(
        &rebind,
        &["source-control:write"]
    ));
    let stop_held: ClientFrame = serde_json::from_value(json!({
        "type": "stop_held_turn",
        "reqId": "r3",
        "clientRequestId": "c3",
        "threadId": "t-1",
        "nativeTurnId": "turn-1"
    }))
    .unwrap();

    let read_only = ["orchestration:read"];
    assert!(phone_frame_allowed_for_scopes(&cards, &read_only));
    assert!(phone_frame_allowed_for_scopes(&pong, &read_only));
    assert!(!phone_frame_allowed_for_scopes(&browse, &read_only));
    assert!(!phone_frame_allowed_for_scopes(&rescan, &read_only));
    assert!(!phone_frame_allowed_for_scopes(&stop_held, &read_only));

    let with_operate = ["orchestration:read", "orchestration:operate"];
    assert!(phone_frame_allowed_for_scopes(&stop_held, &with_operate));

    let with_fs = ["orchestration:read", "filesystem:read"];
    assert!(phone_frame_allowed_for_scopes(&browse, &with_fs));
    assert!(!phone_frame_allowed_for_scopes(&rescan, &with_fs));

    let empty: [&str; 0] = [];
    assert!(phone_frame_allowed_for_scopes(&pong, &empty));
    assert!(!phone_frame_allowed_for_scopes(&cards, &empty));
    assert!(!phone_frame_allowed_for_scopes(&browse, &empty));
}

#[test]
fn phone_remote_thread_frames_match_local_policy() {
    let machine = json!({"nodeId": "peer-1", "name": "Peer"});
    let samples = [
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        json!({"type":"read_page","reqId":"r","threadId":"t","before":5,"limit":10}),
        json!({"type":"send_input","reqId":"r","clientRequestId":"c","threadId":"t","text":"hello","mode":"followup"}),
        json!({"type":"start_thread","reqId":"r","clientRequestId":"c","threadId":"t","kind":"user"}),
        json!({"type":"stop_thread","reqId":"r","clientRequestId":"c","threadId":"t"}),
        json!({"type":"resolve_request","reqId":"r","clientRequestId":"c","threadId":"t","requestId":"q","outcome":"cancel"}),
    ];
    for local in samples {
        let local_frame: ClientFrame =
            serde_json::from_value(local.clone()).unwrap_or_else(|e| panic!("local {local}: {e}"));
        let mut remote = local;
        remote["machine"] = machine.clone();
        let remote_frame: ClientFrame = serde_json::from_value(remote).expect("remote frame");
        assert!(phone_frame_allowed(&local_frame));
        assert_eq!(
            phone_frame_allowed(&remote_frame),
            phone_frame_allowed(&local_frame)
        );
    }
    let resync: ClientFrame =
        serde_json::from_value(json!({"type":"resync_item","subId":"s","itemId":"i"})).unwrap();
    assert!(phone_frame_allowed(&resync));
    // This distinct machine field labels a desktop screen relay and must remain denied.
    let screen: ClientFrame = serde_json::from_value(json!({
        "type":"desktop_screen_attach", "reqId":"r", "version":2,
        "epoch":"0123456789abcdef0123456789abcdef", "relayCredential":"A".repeat(43),
        "machine":"peer-1"
    }))
    .unwrap();
    assert!(!phone_frame_allowed(&screen));
}

#[test]
fn phone_hub_send_keeps_the_owner_fence_across_the_peer_hop() {
    use goat2_host_peer::rpc::{PeerRpcBody, PeerRpcRequest};
    use goat2_host_peer::thread_commands::{clear_thread_command_machine, thread_command_machine};
    let expected =
        json!({"clusterId":"cluster","nodeId":"hub","generation":"7","rosterRevision":"4"});
    let mut frame: ClientFrame = serde_json::from_value(json!({
        "type":"send_input","reqId":"r","clientRequestId":"c","threadId":"chat-mapped",
        "machine":{"nodeId":"hub","name":"Hub"},"text":"hello","mode":"followup",
        "expectedPoolOwner":expected,
    }))
    .unwrap();
    assert!(!phone_frame_allowed_for_scopes(
        &frame,
        &["orchestration:read"]
    ));
    assert!(phone_frame_allowed_for_scopes(
        &frame,
        &["orchestration:operate"]
    ));
    assert_eq!(thread_command_machine(&frame).unwrap().0.node_id, "hub");
    clear_thread_command_machine(&mut frame).unwrap();
    // ui_control.rs sets the peer's from_phone bit only for Workspace controls.
    let request = PeerRpcRequest::new(
        "rpc",
        PeerRpcBody::UiThreadControl {
            frame,
            from_phone: false,
            device: None,
        },
    );
    let wire = serde_json::to_value(&request).unwrap();
    let decoded: PeerRpcRequest = serde_json::from_value(wire).unwrap();
    let PeerRpcBody::UiThreadControl { frame, .. } = decoded.body else {
        panic!("expected remote thread control")
    };
    let forwarded = serde_json::to_value(frame).unwrap();
    assert!(forwarded.get("machine").is_none());
    assert_eq!(forwarded["threadId"], "chat-mapped");
    assert_eq!(forwarded["expectedPoolOwner"], expected);
}

#[test]
fn phone_frame_policy_allows_mobile_and_denies_local_admin_frames() {
    let allowed_samples = [
        json!({"type": "subscribe_cards", "subId": "c1"}),
        json!({"type": "set_push", "coalesceMs": 300}),
        json!({"type": "subscribe_thread", "subId": "t1", "threadId": "th-1"}),
        json!({"type": "unsubscribe", "subId": "c1"}),
        json!({"type": "pong", "at": "2026-12-01T00:00:00Z"}),
        json!({"type": "subscribe_projects", "subId": "p1"}),
        json!({"type": "subscribe_inbox", "subId": "i1"}),
        json!({"type": "subscribe_host_status", "subId": "h1"}),
        json!({"type": "subscribe_fleet", "subId": "f1"}),
        json!({"type": "subscribe_fleet_summary", "subId": "fs1"}),
        json!({
            "type": "open_machine",
            "reqId": "r-om",
            "clientRequestId": "c-om",
            "machine": {"nodeId": "node-1", "name": "Mac Studio"}
        }),
        json!({
            "type": "set_machine_interest",
            "reqId": "r-smi",
            "clientRequestId": "c-smi",
            "machine": {"nodeId": "node-1", "name": "Mac Studio"},
            "level": "visible"
        }),
        json!({"type": "subscribe_settings", "subId": "s1"}),
        json!({"type": "subscribe_memory", "subId": "m1"}),
        json!({"type": "memory_list_files", "reqId": "r-ml", "clientRequestId": "c-ml"}),
        json!({
            "type": "memory_read_file",
            "reqId": "r-mr",
            "clientRequestId": "c-mr",
            "path": "USER.md"
        }),
        json!({
            "type": "memory_write_file",
            "reqId": "r-mw",
            "clientRequestId": "c-mw",
            "path": "USER.md",
            "content": "hello"
        }),
        json!({
            "type": "memory_search",
            "reqId": "r-ms",
            "clientRequestId": "c-ms",
            "query": "hello"
        }),
        json!({
            "type": "memory_forget",
            "reqId": "r-mf",
            "clientRequestId": "c-mf",
            "sentence": "hello"
        }),
        json!({
            "type": "memory_list_history_runs",
            "reqId": "r-mlhr",
            "clientRequestId": "c-mlhr",
            "limit": 10
        }),
        json!({
            "type": "memory_effective_prompt",
            "reqId": "r-mep",
            "clientRequestId": "c-mep"
        }),
        json!({"type": "subscribe_usage", "subId": "u1"}),
        json!({"type": "query_usage", "reqId": "r-qu", "refresh": true}),
        json!({"type": "archive_bot", "reqId": "r9", "clientRequestId": "c9", "botId": "bot-1"}),
        json!({"type": "restore_bot", "reqId": "r10", "clientRequestId": "c10", "botId": "bot-1"}),
        json!({"type": "stop_computer_use", "reqId": "cua-stop-1", "clientRequestId": "cid-stop-1", "reason": "phone_emergency_stop"}),
        // CORE-P9 newly unblocked phone commands:
        json!({
            "type": "workspace_write_file",
            "reqId": "r20",
            "clientRequestId": "c20",
            "cwd": "/tmp/repo",
            "threadId": "thread-1",
            "relativePath": "README.md",
            "contents": "hello"
        }),
        json!({
            "type": "workspace_asset_url",
            "reqId": "r21",
            "clientRequestId": "c21",
            "cwd": "/tmp/repo",
            "relativePath": "logo.png"
        }),
        json!({
            "type": "create_asset_url",
            "reqId": "r22",
            "clientRequestId": "c22",
            "threadId": "th-1",
            "attachmentId": "att-1"
        }),
        json!({
            "type": "create_attachment_upload_url",
            "reqId": "r23",
            "clientRequestId": "c23",
            "threadId": "th-1",
            "attachment": {
                "type": "image",
                "name": "photo.png",
                "mimeType": "image/png",
                "sizeBytes": 128
            }
        }),
        json!({
            "type": "answer_secret_request",
            "reqId": "r24",
            "clientRequestId": "c24",
            "threadId": "th-1",
            "requestId": "req-1",
            "answer": { "type": "decline" }
        }),
        json!({
            "type": "open_project_folder",
            "reqId": "r25",
            "clientRequestId": "c25",
            "workspaceRoot": "/tmp/repo"
        }),
        json!({"type": "rescan_global_skills", "reqId": "r26", "clientRequestId": "c26"}),
        json!({"type": "computer_use_permissions", "reqId": "r27", "clientRequestId": "c27"}),
        json!({"type": "list_desktop_apps", "reqId": "r28", "clientRequestId": "c28"}),
        json!({"type": "list_computer_use_apps", "reqId": "r29", "clientRequestId": "c29", "threadId": "th-1"}),
        json!({"type": "pull_request_list", "reqId": "r30", "clientRequestId": "c30", "cwd": "/repo", "state": "all", "involvement": "all", "limit": 20}),
        json!({"type": "pull_request_search", "reqId": "r31", "clientRequestId": "c31", "cwd": "/repo", "relation": "involved", "state": "open", "limit": 20}),
        json!({"type":"git_create_branch", "reqId":"create", "clientRequestId":"create", "cwd":"/tmp", "branch":"feature"}),
        json!({"type":"git_checkout_branch", "reqId":"checkout", "clientRequestId":"checkout", "cwd":"/tmp", "branch":"main"}),
    ];
    for sample in allowed_samples {
        let frame: ClientFrame = serde_json::from_value(sample.clone())
            .unwrap_or_else(|e| panic!("failed to decode allowed sample {sample}: {e}"));
        assert!(phone_frame_allowed(&frame), "expected allowed for {sample}");
    }

    let denied_samples = [
        json!({"type": "subscribe_phones", "subId": "ph1"}),
        json!({"type": "create_phone_invite", "reqId": "r1", "clientRequestId": "c1"}),
        json!({
            "type": "answer_phone_pairing",
            "reqId": "r2",
            "clientRequestId": "c2",
            "pairingId": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            "accept": true
        }),
        json!({
            "type": "cancel_phone_invite",
            "reqId": "r3",
            "clientRequestId": "c3",
            "inviteId": "0Fh_z1uKAGoODu_-"
        }),
        json!({
            "type": "remove_phones",
            "reqId": "r4",
            "clientRequestId": "c4",
            "phoneIds": ["aaaaaaaaaaaaaaaaaaaaaaaaaa"]
        }),
        json!({"type": "subscribe_storage_cleanup", "subId": "sc1"}),
        json!({"type": "memory_sync_now", "reqId": "r-msync", "clientRequestId": "c-msync"}),
        json!({"type": "memory_compact", "reqId": "r-mc", "clientRequestId": "c-mc"}),
        json!({"type": "memory_rebuild_index", "reqId": "r-mri", "clientRequestId": "c-mri"}),
        json!({"type": "memory_dream_now", "reqId": "r-mdn", "clientRequestId": "c-mdn", "dryRun": true}),
        json!({"type": "memory_cancel_dream", "reqId": "r-mcd", "clientRequestId": "c-mcd"}),
        json!({"type": "memory_dream_pending", "reqId": "r-mdp", "clientRequestId": "c-mdp"}),
        json!({"type": "memory_dream_resolve", "reqId": "r-mdr", "clientRequestId": "c-mdr", "approve": true}),
        json!({"type": "memory_turn_receipt", "reqId": "r-mtr", "clientRequestId": "c-mtr", "threadId": "thread-1", "turnId": "turn-1"}),
        json!({"type": "memory_approve_pending_l1", "reqId": "r-mapl", "clientRequestId": "c-mapl"}),
        json!({"type": "memory_reject_pending_l1", "reqId": "r-mrpl", "clientRequestId": "c-mrpl"}),
        json!({"type": "memory_revert_run", "reqId": "r-mrr", "clientRequestId": "c-mrr", "runId": "run-1"}),
        json!({"type": "memory_semantic_action", "reqId": "r-msa", "clientRequestId": "c-msa", "action": "rebuild"}),
        json!({
            "type": "forget_machine",
            "reqId": "r-fm",
            "clientRequestId": "c-fm",
            "nodeId": "node-1"
        }),
        json!({
            "type": "trust_machine",
            "reqId": "r-tm",
            "clientRequestId": "c-tm",
            "penNodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            "deviceId": "node-1"
        }),
        json!({"type": "update_settings", "reqId": "r12", "clientRequestId": "c12"}),
        json!({"type": "delete_provider_instance", "reqId": "r5", "clientRequestId": "c5", "instanceId": "codex"}),
        json!({"type": "resume_computer_use", "reqId": "r9", "clientRequestId": "c9"}),
        json!({"type": "git_delete_branch", "reqId": "r12", "clientRequestId": "c12", "cwd": "/tmp", "branch": "feat/x"}),
        json!({"type": "revert_checkpoint", "reqId": "r13", "clientRequestId": "c13", "threadId": "th-1", "restoreFiles": true}),
        json!({"type": "delete_bot", "reqId": "r11", "clientRequestId": "c11", "botId": "bot-1"}),
        json!({"type": "list_secrets", "reqId": "sec-1", "clientRequestId": "cid-sec-1"}),
        json!({
            "type": "create_secret",
            "reqId": "sec-2",
            "clientRequestId": "cid-sec-2",
            "name": "API_KEY",
            "scope": "global",
            "value": "canary-super-secret-value-9f8e7d6c"
        }),
        json!({
            "type": "rotate_secret",
            "reqId": "sec-3",
            "clientRequestId": "cid-sec-3",
            "id": "sec_0123456789abcdef0123456789abcdef",
            "value": "canary-super-secret-value-9f8e7d6c"
        }),
        json!({
            "type": "revoke_secret",
            "reqId": "sec-4",
            "clientRequestId": "cid-sec-4",
            "id": "sec_0123456789abcdef0123456789abcdef"
        }),
        json!({
            "type": "link_thread_pull_request",
            "reqId": "r9",
            "clientRequestId": "c9",
            "threadId": "thr-1",
            "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42}
        }),
        json!({
            "type": "unlink_thread_pull_request",
            "reqId": "r10",
            "clientRequestId": "c10",
            "threadId": "thr-1",
            "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42}
        }),
    ];
    for sample in denied_samples {
        let frame: ClientFrame = serde_json::from_value(sample.clone())
            .unwrap_or_else(|e| panic!("failed to decode denied sample {sample}: {e}"));
        assert!(!phone_frame_allowed(&frame), "expected denied for {sample}");
    }
}

#[test]
fn phone_frame_policy_allows_operational_scheduled_tasks_and_owner_writes_only_with_settings_write()
{
    let allowed_samples = [
        json!({
            "type": "list_scheduled_tasks",
            "reqId": "r-list-1",
            "clientRequestId": "c-list-1"
        }),
        json!({
            "type": "list_scheduled_tasks",
            "reqId": "r-list-2",
            "clientRequestId": "c-list-2",
            "projectId": "proj-1"
        }),
        json!({
            "type": "run_scheduled_task",
            "reqId": "r-run-1",
            "clientRequestId": "c-run-1",
            "scheduledTaskId": "task-1"
        }),
        json!({
            "type": "update_scheduled_task",
            "reqId": "r-upd-1",
            "clientRequestId": "c-upd-1",
            "scheduledTaskId": "task-1",
            "enabled": true
        }),
        json!({
            "type": "update_scheduled_task",
            "reqId": "r-upd-2",
            "clientRequestId": "c-upd-2",
            "scheduledTaskId": "task-1",
            "enabled": false
        }),
    ];
    for sample in allowed_samples {
        let frame: ClientFrame = serde_json::from_value(sample.clone())
            .unwrap_or_else(|e| panic!("failed to decode allowed sample {sample}: {e}"));
        assert!(phone_frame_allowed(&frame), "expected allowed for {sample}");
    }

    // Routine writes (W2-B09): an owner phone with orchestration:operate and settings:write may
    // create, edit beyond enabled, and delete; an operate-only phone and a temporary web session may not.
    let owner_write_samples = [
        json!({
            "type": "create_scheduled_task",
            "reqId": "r-create-1",
            "clientRequestId": "c-create-1",
            "title": "Morning check",
            "prompt": "Check build status",
            "schedule": { "type": "interval", "everyMs": 60_000 }
        }),
        json!({
            "type": "delete_scheduled_task",
            "reqId": "r-del-1",
            "clientRequestId": "c-del-1",
            "scheduledTaskId": "task-1"
        }),
        // Update without `enabled` is an edit
        json!({
            "type": "update_scheduled_task",
            "reqId": "r-upd-noop",
            "clientRequestId": "c-upd-noop",
            "scheduledTaskId": "task-1"
        }),
        // Update with `enabled` plus any other mutable field is an edit
        json!({
            "type": "update_scheduled_task",
            "reqId": "r-upd-title",
            "clientRequestId": "c-upd-title",
            "scheduledTaskId": "task-1",
            "enabled": false,
            "title": "Renamed from phone"
        }),
        json!({
            "type": "update_scheduled_task",
            "reqId": "r-upd-prompt",
            "clientRequestId": "c-upd-prompt",
            "scheduledTaskId": "task-1",
            "enabled": false,
            "prompt": "Altered prompt"
        }),
        json!({
            "type": "update_scheduled_task",
            "reqId": "r-upd-schedule",
            "clientRequestId": "c-upd-schedule",
            "scheduledTaskId": "task-1",
            "enabled": false,
            "schedule": { "type": "interval", "everyMs": 120_000 }
        }),
        json!({
            "type": "update_scheduled_task",
            "reqId": "r-upd-notify",
            "clientRequestId": "c-upd-notify",
            "scheduledTaskId": "task-1",
            "enabled": false,
            "notificationPolicy": "failed_runs_only"
        }),
        json!({
            "type": "update_scheduled_task",
            "reqId": "r-upd-fresh-false",
            "clientRequestId": "c-upd-fresh-false",
            "scheduledTaskId": "task-1",
            "enabled": false,
            "freshSession": false
        }),
        json!({
            "type": "update_scheduled_task",
            "reqId": "r-upd-fresh-true",
            "clientRequestId": "c-upd-fresh-true",
            "scheduledTaskId": "task-1",
            "enabled": true,
            "freshSession": true
        }),
    ];
    let operate_only = ["orchestration:read", "orchestration:operate"];
    for sample in owner_write_samples {
        let frame: ClientFrame = serde_json::from_value(sample.clone())
            .unwrap_or_else(|e| panic!("failed to decode owner write sample {sample}: {e}"));
        assert!(
            phone_frame_allowed(&frame),
            "expected allowed for an owner phone: {sample}"
        );
        assert!(
            !phone_frame_allowed_for_scopes(&frame, &operate_only),
            "expected denied without settings:write: {sample}"
        );
        assert!(
            !temporary_web_frame_allowed(&frame),
            "expected denied for temp web: {sample}"
        );
    }

    // A gate script is a command this machine runs unattended: never from a phone.
    let denied_samples = [
        // A binding change moves runs (and gates) to another thread's folder: local-UI only.
        json!({
            "type": "update_scheduled_task",
            "reqId": "r-upd-bound",
            "clientRequestId": "c-upd-bound",
            "scheduledTaskId": "task-1",
            "enabled": false,
            "boundThreadId": "th-1"
        }),
        json!({
            "type": "update_scheduled_task",
            "reqId": "r-upd-unbind",
            "clientRequestId": "c-upd-unbind",
            "scheduledTaskId": "task-1",
            "enabled": false,
            "boundThreadId": null
        }),
        json!({
            "type": "create_scheduled_task",
            "reqId": "r-create-gate",
            "clientRequestId": "c-create-gate",
            "prompt": "Check build status",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "gateScript": "test -f /tmp/flag"
        }),
        json!({
            "type": "update_scheduled_task",
            "reqId": "r-upd-gate",
            "clientRequestId": "c-upd-gate",
            "scheduledTaskId": "task-1",
            "enabled": true,
            "gateTimeoutMs": 1000
        }),
    ];
    for sample in denied_samples {
        let frame: ClientFrame = serde_json::from_value(sample.clone())
            .unwrap_or_else(|e| panic!("failed to decode denied sample {sample}: {e}"));
        assert!(!phone_frame_allowed(&frame), "expected denied for {sample}");
    }
}

#[tokio::test]
async fn phone_gate_close_all_wakes_subscribers() {
    let gate = PhoneGate::new();
    assert!(!gate.is_closed());
    let mut rx = gate.subscribe();
    gate.close_all();
    assert!(gate.is_closed());
    rx.changed().await.unwrap();
    assert!(*rx.borrow());
}

#[tokio::test]
async fn dropping_oneshot_transcribe_future_cancels_backend_session() {
    struct SlowCancelBackend {
        started: Arc<tokio::sync::Notify>,
        cancelled: Arc<tokio::sync::Notify>,
    }

    #[async_trait::async_trait]
    impl SpeechBackend for SlowCancelBackend {
        async fn transcribe_chunk(
            &self,
            _session_id: &str,
            _config: &SpeechSessionConfig,
            _pcm16: &[u8],
            _accelerator: &ActiveAccelerator,
        ) -> Result<Option<String>, SpeechBackendError> {
            self.started.notify_one();
            std::future::pending::<()>().await;
            Ok(None)
        }

        async fn finish_session(
            &self,
            _session_id: &str,
            _config: &SpeechSessionConfig,
            _total_bytes: u64,
            _accelerator: &ActiveAccelerator,
        ) -> Result<String, SpeechBackendError> {
            Ok(String::new())
        }

        async fn cancel_session(&self, _session_id: &str) {
            self.cancelled.notify_one();
        }
    }

    let started = Arc::new(tokio::sync::Notify::new());
    let cancelled = Arc::new(tokio::sync::Notify::new());
    let backend = Arc::new(SlowCancelBackend {
        started: started.clone(),
        cancelled: cancelled.clone(),
    });
    let tmp = tempfile::tempdir().unwrap();
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok".into(),
        backend,
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: None,
    };
    let handle = tokio::spawn({
        let service = service.clone();
        async move {
            let _ = crate::speech::relay::transcribe_pcm16_oneshot(
                &service,
                "drop-sess-1",
                &config,
                &[1, 0, 2, 0],
                None,
            )
            .await;
        }
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("backend transcribe_chunk must start");
    handle.abort();
    let _ = handle.await;
    tokio::time::timeout(Duration::from_secs(5), cancelled.notified())
        .await
        .expect("dropping transcribe_pcm16_oneshot must invoke cancel_session");
}

#[test]
fn mobile_live_view_switch_gates_capabilities_and_preview_frame_scopes() {
    let services = PhoneServices::default();
    let off = phone_mesh_hello_for_live_view(&services, false);
    assert!(!off.capabilities.contains(&"preview_frames".to_owned()));
    assert!(
        !off.capabilities
            .contains(&"browser_preview_frames".to_owned())
    );
    assert!(!off.capabilities.contains(&"live_view_control".to_owned()));
    assert!(
        !off.capabilities
            .contains(&"desktop_live_view_control".to_owned())
    );

    let on = phone_mesh_hello_for_live_view(&services, true);
    assert!(on.capabilities.contains(&"preview_frames".to_owned()));
    assert!(
        on.capabilities
            .contains(&"browser_preview_frames".to_owned())
    );
    assert!(on.capabilities.contains(&"live_view_control".to_owned()));
    assert!(
        on.capabilities
            .contains(&"desktop_live_view_control".to_owned())
    );

    let browser_sub: ClientFrame = serde_json::from_value(json!({
        "type": "subscribe_preview_frames",
        "subId": "pf-b-1",
        "threadId": "t-1",
        "surface": "browser",
        "tabId": "tab-1",
        "maxWidth": 720,
        "frameIntervalMs": 250
    }))
    .expect("decode browser subscribe_preview_frames");
    assert!(phone_frame_allowed_for_scopes(
        &browser_sub,
        &["orchestration:read"]
    ));
    assert!(!phone_frame_allowed_for_scopes(
        &browser_sub,
        &["source-control:write"]
    ));

    for op_frame_json in [
        json!({
            "type": "live_view_take_control",
            "reqId": "r-1",
            "clientRequestId": "c-1",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-1"
        }),
        json!({
            "type": "live_view_release_control",
            "reqId": "r-2",
            "clientRequestId": "c-2",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-1"
        }),
        json!({
            "type": "live_view_input",
            "reqId": "r-3",
            "threadId": "t-1",
            "surface": "browser",
            "tabId": "tab-1",
            "event": { "type": "probe", "x": 10, "y": 20 }
        }),
    ] {
        let op_frame: ClientFrame =
            serde_json::from_value(op_frame_json).expect("decode live_view op");
        assert!(phone_frame_allowed_for_scopes(
            &op_frame,
            &["orchestration:operate"]
        ));
        assert!(!phone_frame_allowed_for_scopes(
            &op_frame,
            &["orchestration:read"]
        ));
    }
}

#[tokio::test]
async fn phone_speech_upgrade_enforces_ws_concurrency_cap_and_duplicate_conflict() {
    use axum::http::header::{CONNECTION, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_VERSION, UPGRADE};

    struct DummySpeechBackend;

    #[async_trait::async_trait]
    impl SpeechBackend for DummySpeechBackend {
        async fn transcribe_chunk(
            &self,
            _session_id: &str,
            _config: &SpeechSessionConfig,
            _pcm16: &[u8],
            _accelerator: &ActiveAccelerator,
        ) -> Result<Option<String>, SpeechBackendError> {
            Ok(None)
        }

        async fn finish_session(
            &self,
            _session_id: &str,
            _config: &SpeechSessionConfig,
            _total_bytes: u64,
            _accelerator: &ActiveAccelerator,
        ) -> Result<String, SpeechBackendError> {
            Ok(String::new())
        }

        async fn cancel_session(&self, _session_id: &str) {}
    }

    struct DummyWsHost {
        store: Arc<dyn crate::store::ThreadStore>,
        cards_tx: tokio::sync::broadcast::Sender<crate::api::CardUpdate>,
        thread_tx: tokio::sync::broadcast::Sender<crate::api::ThreadLive>,
    }

    #[async_trait::async_trait]
    impl WsHost for DummyWsHost {
        fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
            tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
        }

        fn watch_project_clones(
            &self,
        ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
            tokio::sync::watch::channel(Vec::new()).1
        }

        fn watch_projects(
            &self,
        ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
            Ok(tokio::sync::watch::channel(Vec::new()).1)
        }

        fn ui_token(&self) -> String {
            "tok".into()
        }
        fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
            self.store.clone()
        }
        fn bots(&self) -> Vec<goat2_contracts::BotProfile> {
            Vec::new()
        }
        fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<crate::api::CardUpdate> {
            self.cards_tx.subscribe()
        }
        fn watch_thread(
            &self,
            _id: &goat2_contracts::ThreadId,
        ) -> (
            tokio::sync::broadcast::Receiver<crate::api::ThreadLive>,
            Vec<crate::api::StreamingItem>,
        ) {
            (self.thread_tx.subscribe(), Vec::new())
        }
        fn live_streams(
            &self,
            _id: &goat2_contracts::ThreadId,
            _streams: &[u64],
        ) -> std::collections::HashSet<u64> {
            std::collections::HashSet::new()
        }
        fn running_items(
            &self,
            _id: &goat2_contracts::ThreadId,
        ) -> Vec<Arc<goat2_contracts::TurnItem>> {
            Vec::new()
        }
        fn item_is_running(
            &self,
            _id: &goat2_contracts::ThreadId,
            _item: &Arc<goat2_contracts::TurnItem>,
        ) -> bool {
            false
        }
        async fn command(&self, _command: crate::api::Command) -> crate::api::CommandReply {
            Err(crate::api::command_error(
                crate::api::Reason::NotAvailable,
                "unused",
            ))
        }
    }

    let phones = Arc::new(Phones::in_memory());
    let invite = "0Fh_z1uKAGoODu_-";
    let noise_pub = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
    phones.live_invite_for_test(invite);
    let (pairing_id, _) = phones
        .start_pairing(
            invite,
            noise_pub,
            "123456".into(),
            "TestPhone".into(),
            "ios".into(),
            None,
        )
        .unwrap();
    phones.answer(&pairing_id, true).await.unwrap();
    let paired_id = phones.rows()[0].id.clone();
    let client = Arc::new(ServiceClient {
        id: paired_id,
        noise_pub: noise_pub.to_owned(),
        account_verified: false,
    });

    let tmp = tempfile::tempdir().unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(
        crate::store::LaneAStore::open_unsynced(tmp.path())
            .unwrap()
            .0,
    );
    let (cards_tx, _) = tokio::sync::broadcast::channel(4);
    let (thread_tx, _) = tokio::sync::broadcast::channel(4);
    let speech = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok".into(),
        Arc::new(DummySpeechBackend),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );

    let host: Arc<dyn WsHost> = Arc::new(DummyWsHost {
        store,
        cards_tx,
        thread_tx,
    });
    let gate = PhoneGate::new();
    let services = PhoneServices {
        speech: Some(speech.clone()),
        ..PhoneServices::default()
    };
    let router = phone_router_with_services(host, phones, gate, WsOptions::default(), services)
        .layer(axum::middleware::from_fn(
            move |mut req: axum::extract::Request, next: axum::middleware::Next| {
                let client = client.clone();
                async move {
                    req.extensions_mut().insert(ConnectInfo(PhoneAddr(Arc::new(
                        PhoneDeliveryClient::Client((*client).clone()),
                    ))));
                    next.run(req).await
                }
            },
        ));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let http = reqwest::Client::new();
    let ws_upgrade = |sid: &str| {
        let url = format!("http://{addr}/ws/speech/{sid}");
        http.get(url)
            .header(CONNECTION, "Upgrade")
            .header(UPGRADE, "websocket")
            .header(SEC_WEBSOCKET_VERSION, "13")
            .header(SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==")
            .send()
    };

    // Fill all SPEECH_WS_MAX_CONCURRENT (4) permits.
    let mut guards = Vec::new();
    for idx in 0..crate::speech::SPEECH_WS_MAX_CONCURRENT {
        let g = speech
            .try_register_ws_session(format!("ws-active-{idx}"))
            .expect("acquire ws session permit");
        guards.push(g);
    }

    // Duplicate session_id must return 409 CONFLICT.
    let dup_resp = ws_upgrade("ws-active-0").await.unwrap();
    assert_eq!(dup_resp.status(), reqwest::StatusCode::CONFLICT);
    assert_eq!(
        dup_resp.text().await.unwrap(),
        "speech session_id is already active"
    );

    // Distinct 5th session_id while all permits are held must return 429 TOO_MANY_REQUESTS + speech_busy.
    let busy_resp = ws_upgrade("ws-overflow-5").await.unwrap();
    assert_eq!(
        busy_resp.status(),
        reqwest::StatusCode::TOO_MANY_REQUESTS,
        "phone_speech_upgrade must enforce SPEECH_WS_MAX_CONCURRENT with 429"
    );
    let busy_body = busy_resp.text().await.unwrap();
    assert!(
        busy_body.contains("speech_busy"),
        "expected speech_busy in 429 response body, got: {busy_body}"
    );

    // Releasing one permit must allow a new phone WS session to upgrade (101 Switching Protocols).
    guards.pop();
    let (mut ws_stream, upgrade_resp) =
        tokio_tungstenite::connect_async(format!("ws://{addr}/ws/speech/ws-after-release"))
            .await
            .expect("WS upgrade should succeed once a permit is released");
    assert_eq!(
        upgrade_resp.status(),
        axum::http::StatusCode::SWITCHING_PROTOCOLS
    );
    let _ = ws_stream.close(None).await;

    drop(guards);
    srv.abort();
}

#[tokio::test]
async fn account_verified_client_admitted_on_ws_while_unlisted_unverified_returns_403() {
    use axum::http::header::{CONNECTION, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_VERSION, UPGRADE};
    use futures_util::StreamExt as _;

    struct AccountWsHost {
        store: Arc<dyn crate::store::ThreadStore>,
        cards_tx: tokio::sync::broadcast::Sender<crate::api::CardUpdate>,
        thread_tx: tokio::sync::broadcast::Sender<crate::api::ThreadLive>,
    }

    #[async_trait::async_trait]
    impl WsHost for AccountWsHost {
        fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
            tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
        }

        fn watch_project_clones(
            &self,
        ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
            tokio::sync::watch::channel(Vec::new()).1
        }

        fn watch_projects(
            &self,
        ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
            Ok(tokio::sync::watch::channel(Vec::new()).1)
        }

        fn ui_token(&self) -> String {
            "tok".into()
        }
        fn this_machine(&self) -> Option<goat2_contracts::MachineRef> {
            Some(goat2_contracts::MachineRef {
                node_id: "bta2tvttcvlybk73uxfzckcji4".into(),
                name: "mbp-hub".into(),
            })
        }
        fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
            self.store.clone()
        }
        fn bots(&self) -> Vec<goat2_contracts::BotProfile> {
            Vec::new()
        }
        fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<crate::api::CardUpdate> {
            self.cards_tx.subscribe()
        }
        fn watch_thread(
            &self,
            _id: &goat2_contracts::ThreadId,
        ) -> (
            tokio::sync::broadcast::Receiver<crate::api::ThreadLive>,
            Vec<crate::api::StreamingItem>,
        ) {
            (self.thread_tx.subscribe(), Vec::new())
        }
        fn live_streams(
            &self,
            _id: &goat2_contracts::ThreadId,
            _streams: &[u64],
        ) -> std::collections::HashSet<u64> {
            std::collections::HashSet::new()
        }
        fn running_items(
            &self,
            _id: &goat2_contracts::ThreadId,
        ) -> Vec<Arc<goat2_contracts::TurnItem>> {
            Vec::new()
        }
        fn item_is_running(
            &self,
            _id: &goat2_contracts::ThreadId,
            _item: &Arc<goat2_contracts::TurnItem>,
        ) -> bool {
            false
        }
        async fn command(&self, _command: crate::api::Command) -> crate::api::CommandReply {
            Err(crate::api::command_error(
                crate::api::Reason::NotAvailable,
                "unused",
            ))
        }
    }

    let phones = Arc::new(Phones::in_memory());
    let tmp = tempfile::tempdir().unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(
        crate::store::LaneAStore::open_unsynced(tmp.path())
            .unwrap()
            .0,
    );
    let (cards_tx, _) = tokio::sync::broadcast::channel(4);
    let (thread_tx, _) = tokio::sync::broadcast::channel(4);
    let host: Arc<dyn WsHost> = Arc::new(AccountWsHost {
        store,
        cards_tx,
        thread_tx,
    });
    let gate = PhoneGate::new();

    // 1. Unlisted client with account_verified=false is rejected with 403 Forbidden.
    let unlisted = Arc::new(ServiceClient {
        id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        noise_pub: "YmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmI".into(),
        account_verified: false,
    });
    let temp_web_check = TemporaryWebSessions::in_memory();
    assert!(!still_active(
        &gate.subscribe(),
        &phones,
        &temp_web_check,
        &PhoneDeliveryClient::Client((*unlisted).clone()),
    ));
    let unlisted_router = phone_router(
        host.clone(),
        phones.clone(),
        gate.clone(),
        WsOptions::default(),
    )
    .layer(axum::middleware::from_fn({
        let client = unlisted.clone();
        move |mut req: axum::extract::Request, next: axum::middleware::Next| {
            let client = client.clone();
            async move {
                req.extensions_mut().insert(ConnectInfo(PhoneAddr(Arc::new(
                    PhoneDeliveryClient::Client((*client).clone()),
                ))));
                next.run(req).await
            }
        }
    }));
    let unlisted_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let unlisted_addr = unlisted_listener.local_addr().unwrap();
    let unlisted_srv = tokio::spawn(async move {
        let _ = axum::serve(unlisted_listener, unlisted_router).await;
    });
    let resp = reqwest::Client::new()
        .get(format!("http://{unlisted_addr}/ws"))
        .header(CONNECTION, "Upgrade")
        .header(UPGRADE, "websocket")
        .header(SEC_WEBSOCKET_VERSION, "13")
        .header(SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::FORBIDDEN);
    unlisted_srv.abort();

    const PAIRED_KEY: &str = "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg";
    // 2. Same-account verified browser client (unlisted in Phones) is admitted on /ws with Owner scopes.
    let verified = Arc::new(PhoneDeliveryClient::Client(ServiceClient {
        id: "web-acct:0123456789abcdef".into(),
        noise_pub: "YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE".into(),
        account_verified: true,
    }));
    let temp_web = TemporaryWebSessions::in_memory();
    assert!(still_active(
        &gate.subscribe(),
        &phones,
        &temp_web,
        &verified
    ));
    let session = PhoneSession {
        client: verified.clone(),
        phones: phones.clone(),
        temp_web: temp_web.clone(),
        membership: phones.watch_membership(),
        temp_web_rev: temp_web.watch_revocations(),
        gate: gate.subscribe(),
        mobile_live_view: MobileLiveView::Off,
        seal_target: None,
        challenge: None,
        _guard: None,
        _temp_guard: None,
    };
    assert!(session.is_still_active());
    let allowed_frame: ClientFrame =
        serde_json::from_value(json!({ "type": "subscribe_cards", "subId": "c1" })).unwrap();
    let denied_frame: ClientFrame = serde_json::from_value(json!({
        "type": "create_phone_invite",
        "reqId": "r1",
        "clientRequestId": "c1"
    }))
    .unwrap();
    assert!(session.frame_allowed(&allowed_frame));
    assert!(!session.frame_allowed(&denied_frame));
    // Both are for a phone with its own pairing. This browser has only the account.
    let own_phone = PhoneSession {
        client: Arc::new(PhoneDeliveryClient::Client(ServiceClient {
            id: "paired".into(),
            noise_pub: PAIRED_KEY.into(),
            account_verified: false,
        })),
        phones: phones.clone(),
        temp_web: temp_web.clone(),
        membership: phones.watch_membership(),
        temp_web_rev: temp_web.watch_revocations(),
        gate: gate.subscribe(),
        mobile_live_view: MobileLiveView::Off,
        seal_target: None,
        challenge: None,
        _guard: None,
        _temp_guard: None,
    };
    for (kind, op) in [("machine_check", "start"), ("secret_providers", "list")] {
        let frame: ClientFrame = serde_json::from_value(json!({
            "type": kind, "reqId": "r1", "clientRequestId": "c1", "request": { "op": op }
        }))
        .unwrap();
        assert!(!session.frame_allowed(&frame), "{kind}");
        assert!(!own_phone.frame_allowed(&frame), "{kind} before pairing");
        phones.add_phone_for_test("paired", PAIRED_KEY);
        assert!(own_phone.frame_allowed(&frame), "{kind}");
        let _ = phones.remove(&["paired".to_owned()]).await;
    }

    let verified_router =
        phone_router(host, phones, gate, WsOptions::default()).layer(axum::middleware::from_fn({
            let client = verified.clone();
            move |mut req: axum::extract::Request, next: axum::middleware::Next| {
                let client = client.clone();
                async move {
                    req.extensions_mut().insert(ConnectInfo(PhoneAddr(client)));
                    next.run(req).await
                }
            }
        }));
    let verified_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let verified_addr = verified_listener.local_addr().unwrap();
    let verified_srv = tokio::spawn(async move {
        let _ = axum::serve(verified_listener, verified_router).await;
    });

    let (mut ws_stream, upgrade_resp) =
        tokio_tungstenite::connect_async(format!("ws://{verified_addr}/ws"))
            .await
            .expect("account_verified client must be admitted on /ws");
    assert_eq!(
        upgrade_resp.status(),
        axum::http::StatusCode::SWITCHING_PROTOCOLS
    );
    let first = ws_stream
        .next()
        .await
        .expect("expected PhoneHello frame")
        .expect("valid ws frame");
    let text = first.into_text().expect("text PhoneHello");
    let hello: HostFrame = serde_json::from_str(&text).expect("decode PhoneHello");
    match hello {
        HostFrame::PhoneHello {
            phone_id,
            trust_level,
            scopes,
            ..
        } => {
            assert_eq!(phone_id.len(), 26);
            assert!(
                phone_id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b)),
                "phone_id must satisfy ^[a-z2-7]{{26}}$, got {phone_id}"
            );
            assert_eq!(trust_level, Some(goat2_contracts::PhoneTrustLevel::Owner));
            assert_eq!(scopes, Some(crate::phones::default_owner_scopes()));
        }
        other => panic!("expected PhoneHello, got {other:?}"),
    }
    let _ = ws_stream.close(None).await;
    verified_srv.abort();
}

#[test]
fn a_phone_makes_a_new_folder_only_on_its_own_host_with_filesystem_write() {
    let tree: ClientFrame = serde_json::from_value(json!({
        "type": "workspace_create_directory", "reqId": "r", "clientRequestId": "c",
        "cwd": "/repo", "threadId": "t", "relativePath": "src/new"
    }))
    .unwrap();
    let browsed: ClientFrame = serde_json::from_value(json!({
        "type": "create_directory", "reqId": "r", "clientRequestId": "c",
        "parentPath": "~/", "name": "new-app"
    }))
    .unwrap();
    for frame in [&tree, &browsed] {
        assert!(phone_frame_allowed_for_scopes(frame, &["filesystem:write"]));
        assert!(!phone_frame_allowed_for_scopes(
            frame,
            &["filesystem:read", "orchestration:operate"]
        ));
    }
    let elsewhere: ClientFrame = serde_json::from_value(json!({
        "type": "create_directory", "reqId": "r", "clientRequestId": "c",
        "parentPath": "~/", "name": "new-app", "machine": {"nodeId": "cc-07", "name": "cc-07"}
    }))
    .unwrap();
    assert!(!phone_frame_allowed_for_scopes(
        &elsewhere,
        &[
            "filesystem:write",
            "filesystem:read",
            "orchestration:operate"
        ]
    ));
}

#[test]
fn phone_hello_advertises_launch_pages() {
    for push in [false, true] {
        let caps = phone_hello_for(&PhoneServices::default(), push, false).capabilities;
        assert!(
            caps.iter()
                .any(|c| c == goat2_contracts::LAUNCH_PAGES_CAPABILITY)
        );
        assert!(
            caps.iter()
                .any(|c| c == goat2_contracts::DESCENDANT_PAGES_CAPABILITY)
        );
    }
}
