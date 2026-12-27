//! Security regression tests for P0-1 peer RPC capability enforcement, fail-closed `PeerAccess`
//! checks across all 12 privileged UI/fleet handlers, and `UiListRefs` workspace confinement.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{
    ClientFrame, MachineRef, ModelSelection, ProjectText, ProviderInstanceId, RuntimeMode, ThreadId,
};
use goat2_host_peer::peer::PeerRole;
use goat2_host_peer::rpc::{PeerRpcBody, PeerRpcRequest, UiAttachmentMeta, UiListRefsRequest};

use super::*;
use crate::api::WsHost;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

async fn open_test_host(dir: &Path) -> Host {
    let (store, _) = LaneAStore::open(dir).unwrap();
    let host = Host::open(
        HostOptions::new(dir.to_path_buf(), 1, "t".into(), dir.display().to_string()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_machine(MachineRef {
        node_id: "self-host".into(),
        name: "Self Host".into(),
    });
    host.start(&[]).await.unwrap();
    host
}

fn init_git_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    let git = |args: &[&str]| {
        let out = goat2_host_testkit::git()
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test"]);
    std::fs::write(dir.join("README.md"), "hello\n").unwrap();
    git(&["add", "README.md"]);
    git(&["commit", "-q", "-m", "initial"]);
}

fn build_access(worker_id: &str, peer_id: &str) -> Arc<PeerAccess> {
    let access = PeerAccess::new("self-host");
    access.set_members(
        ["self-host", worker_id, peer_id]
            .into_iter()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>(),
    );
    access.set_member_role(worker_id, PeerRole::Worker);
    access.set_member_role(peer_id, PeerRole::Peer);
    access
}

fn all_privileged_peer_rpc_requests(cwd: &str) -> Vec<(&'static str, PeerRpcRequest)> {
    let thread_id = ThreadId::new("thr_nonexistent");
    let ui_settings_frame: ClientFrame = serde_json::from_value(json!({
        "type": "subscribe_settings",
        "subId": "sub-settings"
    }))
    .unwrap();
    let ui_thread_control_frame: ClientFrame = serde_json::from_value(json!({
        "type": "stop_thread",
        "reqId": "r-stop",
        "clientRequestId": "cid-stop",
        "threadId": "thr_nonexistent"
    }))
    .unwrap();
    let ui_asset_open_frame: ClientFrame = serde_json::from_value(json!({
        "type": "create_asset_url",
        "reqId": "r-asset",
        "clientRequestId": "cid-asset",
        "threadId": "thr_nonexistent",
        "attachmentId": "att_1"
    }))
    .unwrap();
    let ui_panel_frame: ClientFrame = serde_json::from_value(json!({
        "type": "git_status",
        "reqId": "r-panel",
        "clientRequestId": "cid-panel",
        "cwd": cwd,
        "threadId": "thr_nonexistent"
    }))
    .unwrap();

    vec![
        (
            "ui_settings",
            PeerRpcRequest::new(
                "req-ui-settings",
                PeerRpcBody::UiSettings {
                    frame: Box::new(ui_settings_frame),
                },
            ),
        ),
        (
            "ui_thread_control",
            PeerRpcRequest::new(
                "req-ui-control",
                PeerRpcBody::UiThreadControl {
                    frame: ui_thread_control_frame,
                    from_phone: false,
                    device: None,
                },
            ),
        ),
        (
            "ui_new_thread_options",
            PeerRpcRequest::new("req-ui-options", PeerRpcBody::UiNewThreadOptions {}),
        ),
        (
            "ui_list_refs",
            PeerRpcRequest::new(
                "req-ui-list-refs",
                PeerRpcBody::UiListRefs {
                    request: UiListRefsRequest {
                        cwd: cwd.to_owned(),
                        query: None,
                        cursor: None,
                        include_matching_remote_refs: false,
                        ref_kind: None,
                        limit: None,
                    },
                },
            ),
        ),
        (
            "ui_start_thread",
            PeerRpcRequest::new(
                "req-ui-start",
                PeerRpcBody::UiStartThread {
                    request: serde_json::from_value(serde_json::json!({
                        "clientRequestId": "cid-ui-start", "title": "Escalated User Thread",
                        "modelSelection": {"instanceId": "codex", "model": "default"},
                        "runtimeMode": "full-access", "cwd": cwd, "text": "escalate"
                    }))
                    .unwrap(),
                },
            ),
        ),
        (
            "ui_asset_open",
            PeerRpcRequest::new(
                "req-ui-asset-open",
                PeerRpcBody::UiAssetOpen {
                    frame: ui_asset_open_frame,
                },
            ),
        ),
        (
            "ui_asset_read",
            PeerRpcRequest::new(
                "req-ui-asset-read",
                PeerRpcBody::UiAssetRead {
                    token: "tok-nonexistent".into(),
                    offset: 0,
                    len: 64,
                },
            ),
        ),
        (
            "opencodex_child_sync",
            PeerRpcRequest::new(
                "req-child-sync",
                PeerRpcBody::OpencodexChildSync {
                    link_id: "link-1".into(),
                },
            ),
        ),
        (
            "fleet_update_report",
            PeerRpcRequest::new(
                "req-fleet-report",
                PeerRpcBody::FleetUpdateReport {
                    fleet: false,
                    force: false,
                    include_runtimes: true,
                },
            ),
        ),
        (
            "fleet_hub",
            PeerRpcRequest::new(
                "req-hub",
                PeerRpcBody::FleetHub {
                    v: 1,
                    scope: "a".repeat(64),
                    request: json!({"kind":"discover"}),
                },
            ),
        ),
        (
            "pool_replica_push",
            PeerRpcRequest::new(
                "req-pool-replica",
                PeerRpcBody::PoolReplicaPush {
                    replica: Box::new(goat2_contracts::pool_replica::PoolReplica {
                        v: goat2_contracts::pool_replica::POOL_REPLICA_VERSION,
                        bot_id: "goat".into(),
                        machine: "worker-node".into(),
                        fence: 1,
                        seq: 1,
                        profile: goat2_contracts::pool_replica::PoolReplicaProfile {
                            default_work_machine_id: None,
                            name: "GOAT".into(),
                            purpose: String::new(),
                            instructions: None,
                            face: None,
                        },
                        conversation: Vec::new(),
                        omitted_messages: 0,
                        memory: None,
                        memory_omitted: false,
                        memory_rev: None,
                        memory_base: None,
                        proactive_claims: None,
                    }),
                },
            ),
        ),
        (
            "machine_drain",
            PeerRpcRequest::new(
                "req-machine-drain",
                PeerRpcBody::MachineDrain {
                    action: goat2_host_peer::rpc::MachineDrainAction::Cordon,
                    if_fence: None,
                },
            ),
        ),
        (
            "fleet_update_apply",
            PeerRpcRequest::new(
                "req-fleet-apply",
                PeerRpcBody::FleetUpdateApply {
                    fleet: false,
                    server_ids: vec!["local:server".into()],
                    runtime_ids: vec!["local:codex".into()],
                    force: false,
                },
            ),
        ),
        (
            "ui_attachment_offer",
            PeerRpcRequest::new(
                "req-att-offer",
                PeerRpcBody::UiAttachmentOffer {
                    thread_id: Some(thread_id.clone()),
                    source_id: "src-1".into(),
                    attachment: UiAttachmentMeta {
                        kind: "file".into(),
                        name: "note.txt".into(),
                        mime_type: "text/plain".into(),
                        size_bytes: 5,
                    },
                    sha256: "0".repeat(64),
                },
            ),
        ),
        (
            "ui_attachment_chunk",
            PeerRpcRequest::new(
                "req-att-chunk",
                PeerRpcBody::UiAttachmentChunk {
                    thread_id: Some(thread_id),
                    attachment_id: "att-1".into(),
                    offset: 0,
                    data: "aGVsbG8=".into(),
                    last: true,
                },
            ),
        ),
        (
            "ui_thread_panel",
            PeerRpcRequest::new(
                "req-ui-panel",
                PeerRpcBody::UiThreadPanel {
                    frame: Box::new(ui_panel_frame),
                    include_review_hunks: false,
                },
            ),
        ),
        (
            "ui_patch_provider_instance",
            PeerRpcRequest::new(
                "req-ui-patch-provider",
                PeerRpcBody::UiPatchProviderInstance {
                    client_request_id: "cid-patch".into(),
                    instance_id: ProviderInstanceId::from("codex"),
                    enabled: Some(true),
                    code_mode: None,
                },
            ),
        ),
        (
            "ui_patch_provider_accounts",
            PeerRpcRequest::new(
                "req-ui-patch-accounts",
                PeerRpcBody::UiPatchProviderAccounts {
                    client_request_id: "cid-patch-accounts".into(),
                    driver: "codex".into(),
                    edit: goat2_contracts::ProviderAccountEdit::SetPaused {
                        instance_id: ProviderInstanceId::from("codex"),
                        paused: true,
                    },
                },
            ),
        ),
        (
            "ui_projects",
            PeerRpcRequest::new(
                "req-ui-projects",
                PeerRpcBody::UiProjects {
                    frame: Box::new(
                        serde_json::from_value(serde_json::json!({
                            "type": "create_project",
                            "reqId": "req-ui-projects",
                            "clientRequestId": "cid-ui-projects",
                            "title": "denied",
                            "workspaceRoot": format!("{cwd}-denied"),
                            "createWorkspaceRootIfMissing": true
                        }))
                        .unwrap(),
                    ),
                },
            ),
        ),
    ]
}

#[tokio::test]
async fn privileged_peer_rpcs_fail_closed_when_access_is_none_or_worker() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("registered-repo");
    init_git_repo(&repo);
    let host = open_test_host(dir.path()).await;
    let _ = host
        .command(ClientFrame::CreateProject {
            req_id: "create-proj".into(),
            client_request_id: "create-proj".into(),
            title: ProjectText::parse("Registered").unwrap(),
            workspace_root: Some(ProjectText::parse(&repo.to_string_lossy()).unwrap()),
            create_workspace_root_if_missing: None,
            default_model_selection: None,
            scripts: None,
            machine: None,
        })
        .await
        .unwrap();

    let before_cards = host.store().cards().len();
    let worker = Peer {
        node_id: "worker-node".into(),
        name: "worker-node".into(),
    };
    let full_peer = Peer {
        node_id: "full-peer".into(),
        name: "full-peer".into(),
    };
    let access = build_access(&worker.node_id, &full_peer.node_id);
    let cwd = repo.to_string_lossy().into_owned();

    // 1. Missing PeerAccess (`None` via handle_peer_rpc) MUST fail closed with PermissionDenied /
    //    `not_allowed` across ALL 12 privileged UI & fleet peer RPC handlers.
    for (name, req) in all_privileged_peer_rpc_requests(&cwd) {
        let resp = handle_peer_rpc(&host, &full_peer, req).await;
        assert!(
            !resp.ok,
            "{name} must fail closed when access is None: {resp:?}"
        );
        let err = resp.error.expect("error payload");
        assert_eq!(
            err.code,
            ErrorCode::PermissionDenied,
            "{name} (access=None) must return PermissionDenied, got {err:?}"
        );
        assert_eq!(
            err.reason, "not_allowed",
            "{name} (access=None) must return not_allowed, got {err:?}"
        );
    }

    // 2. Restricted `PeerRole::Worker` MUST also be rejected with PermissionDenied / `not_allowed`
    //    across ALL 12 handlers (including UiStartThread, UiNewThreadOptions, UiListRefs).
    for (name, req) in all_privileged_peer_rpc_requests(&cwd) {
        let resp = handle_peer_rpc_with_access(&host, &worker, req, Some(&access)).await;
        assert!(!resp.ok, "{name} must reject PeerRole::Worker: {resp:?}");
        let err = resp.error.expect("error payload");
        assert_eq!(
            err.code,
            ErrorCode::PermissionDenied,
            "{name} (Worker) must return PermissionDenied, got {err:?}"
        );
        assert_eq!(
            err.reason, "not_allowed",
            "{name} (Worker) must return not_allowed, got {err:?}"
        );
    }

    // Zero threads were created by any denied UiStartThread attempt.
    assert_eq!(host.store().cards().len(), before_cards);
    // A denied machine_drain (#4438) changed no drain state on this machine.
    assert!(
        crate::control::machine::drain_registry_for_host(&host)
            .snapshot()
            .is_empty()
    );
    // No project and no folder were created by any denied UiProjects attempt (lane RP).
    assert_eq!(host.watch_projects().unwrap().borrow().len(), 1);
    assert!(!std::path::Path::new(&format!("{cwd}-denied")).exists());

    host.shutdown().await;
}

#[tokio::test]
async fn ui_list_refs_confines_cwd_to_registered_live_projects_and_thread_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let registered_repo = dir.path().join("registered-repo");
    let registered_subdir = registered_repo.join("packages").join("app");
    let outside_repo = dir.path().join("outside-secret-repo");
    let archived_repo = dir.path().join("archived-repo");
    let outer_repo = dir.path().join("outer-parent-repo");
    let registered_inner_plain = outer_repo.join("subproject");
    let nonexistent_outside = dir.path().join("does-not-exist-outside");

    init_git_repo(&registered_repo);
    std::fs::create_dir_all(&registered_subdir).unwrap();
    init_git_repo(&outside_repo);
    init_git_repo(&archived_repo);
    init_git_repo(&outer_repo);
    std::fs::create_dir_all(&registered_inner_plain).unwrap();

    #[cfg(unix)]
    let symlink_escape = {
        let link = registered_repo.join("escape-link");
        std::os::unix::fs::symlink(&outside_repo, &link).unwrap();
        link
    };

    let host = open_test_host(dir.path()).await;
    for (title, root) in [
        ("Registered", &registered_repo),
        ("Archived", &archived_repo),
        ("InnerPlain", &registered_inner_plain),
    ] {
        let created = host
            .command(ClientFrame::CreateProject {
                req_id: format!("c-{title}"),
                client_request_id: format!("c-{title}"),
                title: ProjectText::parse(title).unwrap(),
                workspace_root: Some(ProjectText::parse(&root.to_string_lossy()).unwrap()),
                create_workspace_root_if_missing: None,
                default_model_selection: None,
                scripts: None,
                machine: None,
            })
            .await
            .unwrap();
        if title == "Archived" {
            let pid = created.project_created.unwrap().project.id;
            let archive_frame: ClientFrame = serde_json::from_value(json!({
                "type": "update_project",
                "reqId": "arch-1",
                "clientRequestId": "arch-1",
                "projectId": pid,
                "archived": true
            }))
            .unwrap();
            host.command(archive_frame).await.unwrap();
        }
    }

    let full_peer = Peer {
        node_id: "full-peer".into(),
        name: "full-peer".into(),
    };
    let access = build_access("worker-node", &full_peer.node_id);

    let call = |cwd: String| {
        handle_peer_rpc_with_access(
            &host,
            &full_peer,
            PeerRpcRequest::new(
                "req-refs",
                PeerRpcBody::UiListRefs {
                    request: UiListRefsRequest {
                        cwd,
                        query: None,
                        cursor: None,
                        include_matching_remote_refs: false,
                        ref_kind: None,
                        limit: None,
                    },
                },
            ),
            Some(&access),
        )
    };

    // Allowed: registered live project root and a subdirectory inside it.
    for allowed in [&registered_repo, &registered_subdir] {
        let resp = call(allowed.to_string_lossy().into_owned()).await;
        assert!(
            resp.ok,
            "allowed path {} should succeed: {resp:?}",
            allowed.display()
        );
        assert_eq!(resp.value.unwrap()["isRepo"], true);
    }

    // Denied: arbitrary outside repo, archived project repo, nonexistent outside path, and
    // parent-repo escape from a non-git registered subdirectory inside an unregistered outer repo.
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut denied_paths = vec![
        ("outside_repo", outside_repo.clone()),
        ("archived_repo", archived_repo.clone()),
        ("nonexistent_outside", nonexistent_outside.clone()),
        ("parent_repo_escape", registered_inner_plain.clone()),
    ];
    #[cfg(unix)]
    denied_paths.push(("symlink_escape", symlink_escape));

    for (label, path) in denied_paths {
        let resp = call(path.to_string_lossy().into_owned()).await;
        assert!(
            !resp.ok,
            "{label} ({}) must be denied: {resp:?}",
            path.display()
        );
        let err = resp.error.expect("error payload");
        assert_eq!(
            err.code,
            ErrorCode::PermissionDenied,
            "{label} must return PermissionDenied, got {err:?}"
        );
        assert_eq!(
            err.reason, "not_allowed",
            "{label} must return not_allowed, got {err:?}"
        );
    }

    // Relative cwd continues returning invalid_request.
    let rel = call("relative/repo".into()).await;
    assert!(!rel.ok);
    assert_eq!(rel.error.unwrap().reason, "invalid_request");

    host.shutdown().await;
}

#[tokio::test]
async fn peer_rpc_handoff_take_over_and_remote_cua_enforce_acl_and_execute() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path()).await;

    // Create a user thread with an open desktop handoff request.
    let start_frame: ClientFrame = serde_json::from_value(json!({
        "type": "start_thread",
        "reqId": "r-start",
        "clientRequestId": "cid-start",
        "kind": "user",
        "title": "Remote Handoff",
        "modelSelection": {
            "instanceId": "codex",
            "model": "default"
        }
    }))
    .unwrap();
    let started = host.command(start_frame).await.expect("start thread");
    let thread_id = started.thread_id.expect("thread_id");
    let handoff: goat2_contracts::RequestHandoff = serde_json::from_value(serde_json::json!({
        "target": {"kind": "desktop", "controlId": "ctl-1"},
        "title": "Finish a step in System Settings",
        "location": "The desktop on this environment.",
    }))
    .unwrap();
    host.store()
        .append(
            &thread_id,
            vec![goat2_contracts::LogEvent::RequestOpened(
                goat2_contracts::RequestOpened {
                    response_mode: None,
                    restart_questions: None,
                    resumed_after_restart: None,
                    computer_use_app: None,
                    opened_at: None,
                    request_id: "ho-desktop-1".into(),
                    run_id: None,
                    item_id: None,
                    kind: goat2_contracts::RequestKind::Handoff,
                    summary: "Finish a step".into(),
                    context: None,
                    options: None,
                    recommended: None,
                    item: None,
                    origin: Some(goat2_contracts::RequestOrigin::Agent),
                    expires_at: None,
                    secret: None,
                    handoff: Some(handoff.clone()),
                    code_cell_approval: None,
                },
            )],
        )
        .unwrap();

    let access = PeerAccess::new("self-host");
    access.set_members(BTreeSet::from([
        "self-host".to_owned(),
        "full-peer".to_owned(),
        "worker-peer".to_owned(),
        "voter-peer".to_owned(),
        "phone-peer".to_owned(),
    ]));
    access.set_member_role("full-peer", PeerRole::Peer);
    access.set_member_role("worker-peer", PeerRole::Worker);
    access.set_member_role("voter-peer", PeerRole::Voter);
    access.set_member_role("phone-peer", PeerRole::Phone);

    let mk_peer = |id: &str| Peer {
        node_id: id.into(),
        name: id.into(),
    };
    let take_over_frame = ClientFrame::HandoffTakeOver {
        req_id: "r-ho".into(),
        client_request_id: "cid-ho".into(),
        thread_id: thread_id.clone(),
        request_id: "ho-desktop-1".into(),
        machine: None,
    };
    let stop_frame = ClientFrame::StopComputerUse {
        req_id: "r-stop".into(),
        client_request_id: "cid-stop".into(),
        reason: Some("Remote panic stop".into()),
        machine: None,
    };
    let resume_frame = ClientFrame::ResumeComputerUse {
        req_id: "r-resume".into(),
        client_request_id: "cid-resume".into(),
        machine: None,
    };

    // Non-full peers (Worker, Voter, Phone) and revoked peers are strictly denied fail-closed.
    for denied_id in ["worker-peer", "voter-peer", "phone-peer"] {
        let peer = mk_peer(denied_id);
        for frame in [&take_over_frame, &stop_frame, &resume_frame] {
            let resp = handle_peer_rpc_with_access(
                &host,
                &peer,
                PeerRpcRequest::new(
                    "req-denied",
                    PeerRpcBody::UiThreadControl {
                        frame: frame.clone(),
                        from_phone: false,
                        device: None,
                    },
                ),
                Some(&access),
            )
            .await;
            assert!(!resp.ok, "{denied_id} must be denied: {resp:?}");
            let err = resp.error.expect("error");
            assert_eq!(err.code, ErrorCode::PermissionDenied);
            assert_eq!(err.reason, "not_allowed");
        }
    }
    assert!(
        !host.cua_activity_state().emergency_stopped,
        "denied peers must never mutate computer-use state"
    );

    // Owner-trusted full peer succeeds for HandoffTakeOver (does NOT trigger emergency stop).
    let full = mk_peer("full-peer");
    let ho_resp = handle_peer_rpc_with_access(
        &host,
        &full,
        PeerRpcRequest::new(
            "req-ho-ok",
            PeerRpcBody::UiThreadControl {
                frame: take_over_frame.clone(),
                from_phone: false,
                device: None,
            },
        ),
        Some(&access),
    )
    .await;
    assert!(
        ho_resp.ok,
        "full peer handoff_take_over failed: {ho_resp:?}"
    );
    let ho_reply: crate::api::CommandReply =
        serde_json::from_value(ho_resp.value.expect("value")).expect("decode CommandReply");
    let ho_val = ho_reply.expect("handoff_take_over CommandValue");
    let taken = ho_val.handoff_take_over.expect("handoff_take_over result");
    assert_eq!(taken.request_id.as_str(), "ho-desktop-1");
    assert!(taken.taken_over);
    assert!(matches!(
        taken.target,
        Some(goat2_contracts::HandoffTarget::Known(
            goat2_contracts::HandoffTargetKnown::Desktop { .. }
        ))
    ));
    assert!(
        !host.cua_activity_state().emergency_stopped,
        "handoff_take_over must yield thread control without flipping host-wide emergency stop"
    );

    // Owner-trusted full peer succeeds for StopComputerUse and ResumeComputerUse.
    let stop_resp = handle_peer_rpc_with_access(
        &host,
        &full,
        PeerRpcRequest::new(
            "req-stop-ok",
            PeerRpcBody::UiThreadControl {
                frame: stop_frame.clone(),
                from_phone: false,
                device: None,
            },
        ),
        Some(&access),
    )
    .await;
    assert!(
        stop_resp.ok,
        "full peer stop_computer_use failed: {stop_resp:?}"
    );
    let stop_reply: crate::api::CommandReply =
        serde_json::from_value(stop_resp.value.expect("value")).expect("decode CommandReply");
    let stop_val = stop_reply.expect("stop_computer_use CommandValue");
    assert!(
        stop_val
            .computer_use_state
            .expect("computer_use_state")
            .emergency_stopped
    );
    assert!(host.cua_activity_state().emergency_stopped);

    let resume_resp = handle_peer_rpc_with_access(
        &host,
        &full,
        PeerRpcRequest::new(
            "req-resume-ok",
            PeerRpcBody::UiThreadControl {
                frame: resume_frame.clone(),
                from_phone: false,
                device: None,
            },
        ),
        Some(&access),
    )
    .await;
    assert!(
        resume_resp.ok,
        "full peer resume_computer_use failed: {resume_resp:?}"
    );
    let resume_reply: crate::api::CommandReply =
        serde_json::from_value(resume_resp.value.expect("value")).expect("decode CommandReply");
    let resume_val = resume_reply.expect("resume_computer_use CommandValue");
    assert!(
        !resume_val
            .computer_use_state
            .expect("computer_use_state")
            .emergency_stopped
    );
    assert!(!host.cua_activity_state().emergency_stopped);

    // Disconnected remote `machine` on StopComputerUse / ResumeComputerUse fails closed and
    // NEVER stops or resumes the local gateway host.
    let remote = MachineRef {
        node_id: "offline-peer".into(),
        name: "Offline Peer".into(),
    };
    let stop_remote = host
        .command(ClientFrame::StopComputerUse {
            req_id: "r-stop-rem".into(),
            client_request_id: "cid-stop-rem".into(),
            reason: Some("Stop remote only".into()),
            machine: Some(remote.clone()),
        })
        .await;
    assert!(
        stop_remote.is_err(),
        "disconnected remote stop must fail closed"
    );
    assert!(
        !host.cua_activity_state().emergency_stopped,
        "disconnected remote stop must never stop local gateway host"
    );

    // Put local host into emergency_stopped = true, then verify disconnected remote resume never
    // accidentally clears the local host's emergency stop.
    let _ = host.emergency_stop_computer_use("local stop").await;
    assert!(host.cua_activity_state().emergency_stopped);
    let resume_remote = host
        .command(ClientFrame::ResumeComputerUse {
            req_id: "r-resume-rem".into(),
            client_request_id: "cid-resume-rem".into(),
            machine: Some(remote),
        })
        .await;
    assert!(
        resume_remote.is_err(),
        "disconnected remote resume must fail closed"
    );
    assert!(
        host.cua_activity_state().emergency_stopped,
        "disconnected remote resume must never clear local gateway host's emergency stop"
    );

    host.shutdown().await;
}

#[tokio::test]
async fn peer_rpc_send_input_with_context_records_and_model_override_round_trips_and_enforces_access()
 {
    let tmp = tempfile::tempdir().unwrap();
    let host = open_test_host(tmp.path()).await;
    let access = build_access("worker-node", "full-peer");

    let wire = json!({
        "reqId": "req-send-4450",
        "body": {
            "op": "ui_thread_control",
            "frame": {
                "type": "send_input",
                "reqId": "r-send-4450",
                "clientRequestId": "cid-send-4450",
                "threadId": "thr_missing_4450",
                "text": "check context",
                "mode": "followup",
                "contextRecords": [
                    {
                        "kind": "thread",
                        "mentionId": "m_1",
                        "threadId": "thr_ctx",
                        "title": "Mentioned thread",
                        "machine": { "nodeId": "full-peer", "name": "Travel Mac" }
                    }
                ],
                "modelOverride": {
                    "selection": {
                        "instanceId": "codex",
                        "model": "gpt-6.1-terra"
                    }
                }
            }
        }
    });
    let req: PeerRpcRequest = serde_json::from_value(wire.clone())
        .expect("send_input with contextRecords + modelOverride must decode");

    // Non-full peer (Worker) must still be denied fail-closed before command execution.
    let worker = Peer {
        node_id: "worker-node".into(),
        name: "Worker Node".into(),
    };
    let denied = handle_peer_rpc_with_access(&host, &worker, req.clone(), Some(&access)).await;
    assert!(!denied.ok, "worker must be denied ui_thread_control");
    let denied_err = denied.error.expect("denied error");
    assert_eq!(denied_err.code, ErrorCode::PermissionDenied);

    // Full peer passes wire decode and access checks and reaches the host command handler
    // (returning thread_not_found for the nonexistent thread, never bad_frame).
    let full = Peer {
        node_id: "full-peer".into(),
        name: "Travel Mac".into(),
    };
    let resp = handle_peer_rpc_with_access(&host, &full, req, Some(&access)).await;
    assert!(
        resp.ok,
        "full peer send_input must reach command handler (got outer RPC error: {resp:?})"
    );
    let reply: crate::api::CommandReply =
        serde_json::from_value(resp.value.expect("value")).expect("decode CommandReply");
    let cmd_err = reply.expect_err("nonexistent thread should return CommandError");
    assert_eq!(cmd_err.reason, "thread_not_found");

    // A protected frame still needs ControlThreads. The authorized command reaches
    // this standalone host with its expectation intact and is rejected before dispatch.
    let mut pooled = wire;
    pooled["body"]["frame"]["clientRequestId"] = json!("cid-send-pooled");
    pooled["body"]["frame"]["expectedPoolOwner"] = json!({
        "clusterId": "cluster", "generation": "2", "rosterRevision": "1", "nodeId": "hub"
    });
    let pooled: PeerRpcRequest = serde_json::from_value(pooled).unwrap();
    let denied = handle_peer_rpc_with_access(&host, &worker, pooled.clone(), Some(&access)).await;
    assert_eq!(denied.error.unwrap().code, ErrorCode::PermissionDenied);
    let delivered = handle_peer_rpc_with_access(&host, &full, pooled, Some(&access)).await;
    assert!(delivered.ok);
    let refusal: crate::api::CommandReply =
        serde_json::from_value(delivered.value.unwrap()).unwrap();
    assert_eq!(refusal.unwrap_err().reason, "not_available");

    host.shutdown().await;
}

#[tokio::test]
async fn ui_thread_control_forwards_send_input_with_context_records_and_model_override_end_to_end()
{
    use std::sync::Mutex;

    use futures_util::{SinkExt, StreamExt};
    use goat2_contracts::{
        ComposerContextRecord, HostFrame, InputMode, MeshHello, ReplyModelOverride, ThreadKind,
    };
    use goat2_host_peer::peer::{MESH_CAP_REMOTE_DISPATCH, MESH_CAP_UI_THREAD_CONTROL};
    use goat2_host_peer::rpc::{OpenedPeerStream, PeerDialer, RemoteDialError};
    use tokio_tungstenite::tungstenite::Message;

    const SENDER_ID: &str = "travel-mac";
    const RECEIVER_ID: &str = "cc-09";

    struct LoopbackUiControlDialer {
        receiver: Host,
        access: Arc<PeerAccess>,
        caps: Vec<String>,
        simulate_old_peer_bad_frame: bool,
        seen_wire: Arc<Mutex<Vec<Value>>>,
    }

    #[async_trait::async_trait]
    impl PeerDialer for LoopbackUiControlDialer {
        fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
            (device_id == RECEIVER_ID).then(|| RECEIVER_ID.to_owned())
        }
        fn is_bound_peer(&self, node_id: &str) -> bool {
            node_id == RECEIVER_ID
        }
        async fn open_rpc_stream(&self, _host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            let (client, server) = tokio::io::duplex(1 << 16);
            let receiver = self.receiver.clone();
            let access = self.access.clone();
            let caps = self.caps.clone();
            let simulate_old = self.simulate_old_peer_bad_frame;
            let seen_wire = self.seen_wire.clone();
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let hello = HostFrame::MeshHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: caps,
                        host_version: "test".into(),
                    },
                    machine: MachineRef {
                        node_id: RECEIVER_ID.into(),
                        name: "cc-09".into(),
                    },
                };
                ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                    .await
                    .unwrap();
                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    let raw: Value = serde_json::from_str(&text).unwrap();
                    seen_wire.lock().unwrap().push(raw.clone());
                    let resp = if simulate_old {
                        PeerRpcResponse::err(
                            raw["reqId"].as_str().unwrap_or_default().to_owned(),
                            ErrorCode::InvalidRequest,
                            "bad_frame",
                            "Invalid peer RPC request",
                            false,
                        )
                    } else {
                        let req: PeerRpcRequest =
                            serde_json::from_str(&text).expect("receiver PeerRpcRequest decode");
                        let peer = Peer {
                            node_id: SENDER_ID.into(),
                            name: "Travel Mac".into(),
                        };
                        handle_peer_rpc_with_access(&receiver, &peer, req, Some(&access)).await
                    };
                    let _ = ws
                        .send(Message::Text(serde_json::to_string(&resp).unwrap().into()))
                        .await;
                }
            });
            Ok(OpenedPeerStream {
                stream: crate::ws::peer::peer_io(Vec::new(), client),
                peer_node_id: RECEIVER_ID.into(),
                peer_name: "cc-09".into(),
                expect_device: Some(RECEIVER_ID.into()),
            })
        }
    }

    let sender_dir = tempfile::tempdir().unwrap();
    let receiver_dir = tempfile::tempdir().unwrap();
    let sender = open_test_host(sender_dir.path()).await;
    sender.set_machine(MachineRef {
        node_id: SENDER_ID.into(),
        name: "Travel Mac".into(),
    });

    // Receiver with bot_model_policy enabled so one-reply model overrides are accepted.
    let (store, _) = LaneAStore::open(receiver_dir.path()).unwrap();
    let mut receiver_opts = HostOptions::new(
        receiver_dir.path().to_path_buf(),
        1,
        "t".into(),
        receiver_dir.path().display().to_string(),
    );
    receiver_opts.bot_model_policy = Some(true);
    let receiver = Host::open(
        receiver_opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(receiver_dir.path()).unwrap(),
    )
    .unwrap();
    receiver.set_machine(MachineRef {
        node_id: RECEIVER_ID.into(),
        name: "cc-09".into(),
    });
    receiver.start(&[]).await.unwrap();

    // Create a real thread on the receiver host.
    let started = receiver
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            req_id: "r-start".into(),
            client_request_id: "cid-start".into(),
            kind: ThreadKind::User,
            title: Some("Remote thread".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            machine: None,
            model_selection: Some(ModelSelection {
                instance_id: "fake".into(),
                model: "fake-model".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            interaction_mode: None,
            cwd: Some(receiver_dir.path().display().to_string()),
            text: None,
            attachments: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
            context_records: None,
        })
        .await
        .expect("start thread on receiver");
    let thread_id = started.thread_id.expect("receiver threadId");

    let access = PeerAccess::new(RECEIVER_ID);
    access.set_members(BTreeSet::from([
        RECEIVER_ID.to_owned(),
        SENDER_ID.to_owned(),
    ]));
    access.set_member_role(SENDER_ID, PeerRole::Peer);

    let remote_machine = MachineRef {
        node_id: RECEIVER_ID.into(),
        name: "cc-09".into(),
    };
    let sample_context = vec![ComposerContextRecord::thread(
        "m_1",
        thread_id.as_str().to_owned(),
        Some("Remote thread"),
        Some(remote_machine.clone()),
    )];
    let sample_override = Box::new(ReplyModelOverride {
        selection: ModelSelection {
            instance_id: "fake".into(),
            model: "fake-model".into(),
            options: None,
        },
        consent: None,
    });

    // 1a. Remote send_input with `contextRecords` succeeds end-to-end on the receiver thread.
    let seen_wire = Arc::new(Mutex::new(Vec::new()));
    sender.set_peer_dialer(Arc::new(LoopbackUiControlDialer {
        receiver: receiver.clone(),
        access: access.clone(),
        caps: vec![
            MESH_CAP_REMOTE_DISPATCH.to_owned(),
            MESH_CAP_UI_THREAD_CONTROL.to_owned(),
            goat2_contracts::BOT_MODEL_POLICY_CAPABILITY.to_owned(),
        ],
        simulate_old_peer_bad_frame: false,
        seen_wire: seen_wire.clone(),
    }));
    let ctx_send_res = sender
        .command(ClientFrame::SendInput {
            req_id: "r-e2e-1a".into(),
            client_request_id: "cid-e2e-1a".into(),
            thread_id: thread_id.clone(),
            machine: Some(remote_machine.clone()),
            text: "hello with context".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            context_records: Some(sample_context.clone()),
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await;
    assert!(
        ctx_send_res.is_ok(),
        "remote send_input with contextRecords must succeed end-to-end: {ctx_send_res:?}"
    );
    {
        let captured = seen_wire.lock().unwrap();
        assert_eq!(captured.len(), 1, "expected 1 wire RPC frame");
        assert!(captured[0]["body"]["frame"].get("machine").is_none());
        assert!(captured[0]["body"]["frame"].get("contextRecords").is_some());
    }

    // 1b. Peer advertises BOT_MODEL_POLICY_CAPABILITY: send_input with BOTH contextRecords and
    //     modelOverride decodes on receiver and reaches the receiver's model-policy validator
    //     (never bad_frame, never remote_outdated, never pre-send refusal).
    seen_wire.lock().unwrap().clear();
    let send_res = sender
        .command(ClientFrame::SendInput {
            req_id: "r-e2e-1b".into(),
            client_request_id: "cid-e2e-1b".into(),
            thread_id: thread_id.clone(),
            machine: Some(remote_machine.clone()),
            text: "hello with context + override".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            context_records: Some(sample_context.clone()),
            expected_pool_owner: None,
            model_override: Some(sample_override.clone()),
            quoted_message: None,
        })
        .await;
    if let Err(err) = &send_res {
        assert_ne!(err.reason, "bad_frame", "unexpected bad_frame: {err:?}");
        assert_ne!(
            err.reason, "remote_outdated",
            "unexpected remote_outdated: {err:?}"
        );
        assert!(
            !err.message
                .contains("does not run one-reply model overrides"),
            "peer advertised bot_model_policy/1 so override must not be refused pre-send: {err:?}"
        );
        assert_eq!(
            err.details
                .as_ref()
                .and_then(|d| d.get("selection"))
                .and_then(|s| s.get("model"))
                .and_then(Value::as_str),
            Some("fake-model"),
            "expected receiver's ModelUnavailable policy evaluation, got: {err:?}"
        );
    }
    let captured = seen_wire.lock().unwrap().clone();
    assert_eq!(captured.len(), 1, "expected 1 wire RPC frame");
    assert!(captured[0]["body"]["frame"].get("machine").is_none());
    assert!(captured[0]["body"]["frame"].get("contextRecords").is_some());
    assert!(captured[0]["body"]["frame"].get("modelOverride").is_some());

    // 2. Empty `contextRecords: Some(vec![])` is stripped before sending so older peers never see it.
    seen_wire.lock().unwrap().clear();
    let empty_ctx_res = sender
        .command(ClientFrame::SendInput {
            req_id: "r-e2e-2".into(),
            client_request_id: "cid-e2e-2".into(),
            thread_id: thread_id.clone(),
            machine: Some(remote_machine.clone()),
            text: "hello with empty context".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            context_records: Some(Vec::new()),
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await;
    assert!(
        empty_ctx_res.is_ok(),
        "send_input with empty contextRecords failed: {empty_ctx_res:?}"
    );
    let captured = seen_wire.lock().unwrap().clone();
    assert_eq!(captured.len(), 1);
    assert!(
        captured[0]["body"]["frame"].get("contextRecords").is_none(),
        "empty contextRecords must be omitted from wire JSON: {}",
        captured[0]
    );

    // 3. Peer WITHOUT BOT_MODEL_POLICY_CAPABILITY: modelOverride is refused fail-closed pre-send
    //    with `not_available` and ZERO RPC frames are sent.
    let seen_no_policy = Arc::new(Mutex::new(Vec::new()));
    sender.set_peer_dialer(Arc::new(LoopbackUiControlDialer {
        receiver: receiver.clone(),
        access: access.clone(),
        caps: vec![
            MESH_CAP_REMOTE_DISPATCH.to_owned(),
            MESH_CAP_UI_THREAD_CONTROL.to_owned(),
        ],
        simulate_old_peer_bad_frame: false,
        seen_wire: seen_no_policy.clone(),
    }));
    let no_policy_err = sender
        .command(ClientFrame::SendInput {
            req_id: "r-e2e-3".into(),
            client_request_id: "cid-e2e-3".into(),
            thread_id: thread_id.clone(),
            machine: Some(remote_machine.clone()),
            text: "override without peer support".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            context_records: None,
            expected_pool_owner: None,
            model_override: Some(sample_override),
            quoted_message: None,
        })
        .await
        .expect_err("missing bot_model_policy/1 must refuse modelOverride pre-send");
    assert_eq!(no_policy_err.reason, "not_available");
    assert!(
        seen_no_policy.lock().unwrap().is_empty(),
        "must not send RPC frame when peer lacks bot_model_policy/1"
    );

    // 4. Pre-#4450 peer rejecting `contextRecords` with `InvalidRequest`/`bad_frame`: translated
    //    into an actionable `remote_outdated` error.
    let seen_old = Arc::new(Mutex::new(Vec::new()));
    sender.set_peer_dialer(Arc::new(LoopbackUiControlDialer {
        receiver: receiver.clone(),
        access,
        caps: vec![
            MESH_CAP_REMOTE_DISPATCH.to_owned(),
            MESH_CAP_UI_THREAD_CONTROL.to_owned(),
        ],
        simulate_old_peer_bad_frame: true,
        seen_wire: seen_old,
    }));
    let outdated_err = sender
        .command(ClientFrame::SendInput {
            req_id: "r-e2e-4".into(),
            client_request_id: "cid-e2e-4".into(),
            thread_id,
            machine: Some(remote_machine),
            text: "context to pre-4450 peer".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            context_records: Some(sample_context),
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .expect_err("pre-4450 bad_frame must fail with remote_outdated");
    assert_eq!(outdated_err.code, ErrorCode::FailedPrecondition);
    assert_eq!(outdated_err.reason, "remote_outdated");
    assert!(!outdated_err.retryable);

    sender.shutdown().await;
    receiver.shutdown().await;
}

/// This machine and one SSH host; every update it is asked for is recorded, and so is its own server restart.
#[derive(Default)]
struct RecordingFleet {
    events: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl crate::service::fleet_updater::FleetBackend for RecordingFleet {
    async fn discover_targets(
        &self,
        _: Option<&[String]>,
    ) -> Vec<crate::service::fleet_updater::FleetTarget> {
        let target = |id: &str, local: bool| crate::service::fleet_updater::FleetTarget {
            id: id.into(),
            host: id.into(),
            machine_label: id.into(),
            is_local: local,
            platform: "linux-x64".into(),
            aliases: vec![id.into()],
        };
        vec![target("local", true), target("other-box", false)]
    }
    async fn probe_server(
        &self,
        _: &crate::service::fleet_updater::FleetTarget,
    ) -> Result<Vec<crate::service::fleet_updater::ServerProbeSnapshot>, String> {
        Ok(vec![crate::service::fleet_updater::ServerProbeSnapshot {
            kind: goat2_contracts::FleetServerKind::HostServer,
            platform: "linux-x64".into(),
            current_version: Some("1.0.0".into()),
            available_version: Some("1.1.0".into()),
            selectable: true,
            reason: None,
        }])
    }
    async fn probe_runtimes(
        &self,
        _: &crate::service::fleet_updater::FleetTarget,
    ) -> Result<Vec<crate::service::fleet_updater::RuntimeProbeSnapshot>, String> {
        Ok(vec![crate::service::fleet_updater::RuntimeProbeSnapshot {
            runtime: "codex".into(),
            kind: goat2_contracts::FleetRuntimeKind::ProviderCli,
            open_codex_role: None,
            current_version: Some("0.1.0".into()),
            available_version: Some("0.2.0".into()),
            selectable: true,
            reason: None,
            migrate_from: None,
        }])
    }
    async fn apply_server_update(
        &self,
        target: &crate::service::fleet_updater::FleetTarget,
        _: &goat2_contracts::FleetServerUpdateEntry,
    ) -> Result<crate::service::fleet_updater::ApplyStepOutcome, String> {
        self.events
            .lock()
            .unwrap()
            .push(format!("server@{}", target.id));
        Ok(crate::service::fleet_updater::ApplyStepOutcome {
            status: goat2_contracts::FleetApplyItemStatus::Updated,
            from_version: Some("1.0.0".into()),
            to_version: Some("1.1.0".into()),
        })
    }
    async fn apply_runtime_update(
        &self,
        target: &crate::service::fleet_updater::FleetTarget,
        entry: &goat2_contracts::FleetRuntimeUpdateEntry,
    ) -> Result<crate::service::fleet_updater::ApplyStepOutcome, String> {
        self.events
            .lock()
            .unwrap()
            .push(format!("{}@{}", entry.runtime, target.id));
        Ok(crate::service::fleet_updater::ApplyStepOutcome {
            status: goat2_contracts::FleetApplyItemStatus::Updated,
            from_version: Some("0.1.0".into()),
            to_version: Some("0.2.0".into()),
        })
    }
    async fn sync_opencodex(
        &self,
        _: &crate::service::fleet_updater::FleetTarget,
        _: goat2_contracts::OpenCodexRole,
    ) -> Result<u32, String> {
        Err("unused".into())
    }
    async fn start_staged_server_update(&self, _interrupt_running: bool) -> Result<(), String> {
        self.events.lock().unwrap().push("restart".into());
        Ok(())
    }
}

/// `fleet_update_apply`: another machine's Update dialog updates this machine only as a full peer, only this
/// machine's own rows (never a third machine through it, even one this machine's own check knows), and this host's
/// restart onto a new server starts last, after every other update and before the answer goes out.
#[tokio::test]
async fn fleet_update_apply_updates_only_this_machine_and_only_for_a_full_peer() {
    use goat2_contracts::{FleetApplyItemStatus, FleetUpdateApplyResult};
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path()).await;
    let backend = Arc::new(RecordingFleet::default());
    let updater = Arc::new(crate::service::fleet_updater::FleetUpdater::new(
        backend.clone(),
    ));
    host.set_fleet_updater(updater.clone());
    // This machine's own check knows other-box, so its rows resolve here.
    let checked = updater.check(true, None).await;
    assert!(
        checked
            .app_and_servers
            .iter()
            .any(|e| e.id == "other-box:server"),
        "{checked:?}"
    );
    let worker = Peer {
        node_id: "worker-node".into(),
        name: "worker-node".into(),
    };
    let full_peer = Peer {
        node_id: "full-peer".into(),
        name: "full-peer".into(),
    };
    let access = build_access(&worker.node_id, &full_peer.node_id);
    let request = || {
        PeerRpcRequest::new(
            "req-apply",
            PeerRpcBody::FleetUpdateApply {
                fleet: false,
                server_ids: vec!["local:server".into(), "other-box:server".into()],
                runtime_ids: vec!["local:codex".into(), "other-box:codex".into()],
                force: false,
            },
        )
    };

    for resp in [
        handle_peer_rpc(&host, &full_peer, request()).await,
        handle_peer_rpc_with_access(&host, &worker, request(), Some(&access)).await,
    ] {
        assert!(!resp.ok, "{resp:?}");
        assert_eq!(resp.error.expect("error").reason, "not_allowed");
    }
    assert!(backend.events.lock().unwrap().is_empty());

    let resp = handle_peer_rpc_with_access(&host, &full_peer, request(), Some(&access)).await;
    assert!(resp.ok, "{resp:?}");
    let result: FleetUpdateApplyResult =
        serde_json::from_value(resp.value.expect("value")).unwrap();
    let status = |items: &[goat2_contracts::FleetApplyItemResult], id: &str| {
        items
            .iter()
            .find(|i| i.id == id)
            .unwrap_or_else(|| panic!("no {id}: {result:?}"))
            .status
    };
    assert_eq!(
        status(&result.servers, "local:server"),
        FleetApplyItemStatus::Updated
    );
    assert_eq!(
        status(&result.runtimes, "local:codex"),
        FleetApplyItemStatus::Updated
    );
    assert_eq!(
        status(&result.servers, "other-box:server"),
        FleetApplyItemStatus::Failed
    );
    assert_eq!(
        status(&result.runtimes, "other-box:codex"),
        FleetApplyItemStatus::Failed
    );
    assert_eq!(
        *backend.events.lock().unwrap(),
        vec!["server@local", "codex@local", "restart"]
    );
    host.shutdown().await;
}

#[tokio::test]
async fn fleet_proxy_requires_remote_update_and_a_local_hub() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path()).await;
    let worker = Peer {
        node_id: "worker-node".into(),
        name: "worker".into(),
    };
    let full = Peer {
        node_id: "full-peer".into(),
        name: "full".into(),
    };
    let access = build_access(&worker.node_id, &full.node_id);
    for body in [
        PeerRpcBody::FleetUpdateReport {
            fleet: true,
            force: true,
            include_runtimes: true,
        },
        PeerRpcBody::FleetUpdateApply {
            fleet: true,
            force: true,
            server_ids: vec!["local:server".into()],
            runtime_ids: vec![],
        },
    ] {
        for peer in [&worker, &full] {
            let response = handle_peer_rpc_with_access(
                &host,
                peer,
                PeerRpcRequest::new("req-fleet", body.clone()),
                Some(&access),
            )
            .await;
            assert!(!response.ok);
            let error = response.error.unwrap();
            assert_eq!(error.reason, "not_allowed");
            assert_eq!(
                error.message.contains("not the fleet's Pen Hub"),
                peer.node_id == full.node_id,
                "{error:?}"
            );
        }
    }
}
/// Off /mesh/rpc (no Pen session proved the caller's key) the request is refused whoever asks, before anything runs:
/// no record, no process. /mesh/rpc serves it through goat2_host_ports::opencodex_child_link.
#[tokio::test]
async fn opencodex_child_link_needs_a_bound_pen_member_on_its_own_session() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path()).await;
    let worker = Peer {
        node_id: "worker-node".into(),
        name: "worker-node".into(),
    };
    let full_peer = Peer {
        node_id: "full-peer".into(),
        name: "full-peer".into(),
    };
    let access = build_access(&worker.node_id, &full_peer.node_id);
    let attach = || {
        PeerRpcRequest::new(
            "req-link",
            PeerRpcBody::OpencodexChildLink {
                request: serde_json::from_value(json!({
                    "action": "attach", "linkId": "lnk_00000000000000ab", "apiKeyId": "key_1",
                    "key": "ocx_data_0123456789abcdef0123456789abcdef01234567",
                    "tunnelPort": 19200, "homeListenerPort": 4510
                }))
                .unwrap(),
            },
        )
    };
    let resp = handle_peer_rpc_with_access(&host, &full_peer, attach(), Some(&access)).await;
    let err = resp.error.expect("refused");
    assert_eq!(
        (err.code, err.reason.as_str()),
        (ErrorCode::PermissionDenied, "not_pen_member")
    );
    assert!(!err.message.contains("0123456789abcdef"));
    // A worker or an asker without access gets the same answer: the in-process path never serves it.
    let resp = handle_peer_rpc_with_access(&host, &worker, attach(), Some(&access)).await;
    assert_eq!(resp.error.expect("refused").reason, "not_pen_member");
    let resp = handle_peer_rpc(&host, &full_peer, attach()).await;
    assert_eq!(resp.error.expect("refused").reason, "not_pen_member");
    assert!(
        !dir.path()
            .join(goat2_host_service::service::opencodex_child_link::RECORD_FILE)
            .exists()
    );
    host.shutdown().await;
}

/// The peer router's wait for Pen to know its members, before the OpenCodex Child link is restored, holds the host
/// and so its store lock. The host's shutdown must end that wait at once: a restarted peer reopens the data folder
/// right after, and a two-minute wait left it `Locked` (remote_dispatch_pen2 restart tests).
#[tokio::test]
async fn opencodex_child_link_restore_wait_lets_go_of_the_host_at_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path()).await;
    let served: Arc<dyn WsHost> = Arc::new(host.clone());
    let held = Arc::downgrade(&served);
    goat2_host_ports::opencodex_child_link::restore_when_ready(served);
    tokio::task::yield_now().await;
    assert_eq!(
        held.strong_count(),
        1,
        "the wait holds the host while Pen knows no member"
    );
    host.shutdown().await;
    // The shutdown woke the wait; give it its turns on this runtime (no clock involved).
    for _ in 0..64 {
        if held.strong_count() == 0 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        held.strong_count(),
        0,
        "the wait still holds the host after shutdown"
    );
}

/// A send to a Hub's bot is bound to the exact Hub owner. A rewind names none, so a peer cannot edit or switch
/// such a chat, while the same command on a user thread reaches the actor.
#[tokio::test]
async fn a_peer_never_rewinds_the_chat_of_a_hub_managed_bot() {
    let tmp = tempfile::tempdir().unwrap();
    let card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    {
        let (store, _) = LaneAStore::open(tmp.path()).unwrap();
        for (id, kind) in [
            ("thr-bot", goat2_contracts::ThreadKind::Bot),
            ("thr-user", goat2_contracts::ThreadKind::User),
        ] {
            crate::store::ThreadStore::create(
                &store,
                &ThreadId::new(id),
                goat2_contracts::ThreadCreated {
                    capability_ceiling: None,
                    kind,
                    title: id.into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: card.engine.clone(),
                    follow_up_mode: goat2_contracts::FollowUpMode::Followup,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        }
    }
    std::fs::write(tmp.path().join("fleet-assignment.json"), "{}").unwrap();
    let host = open_test_host(tmp.path()).await;
    assert!(host.hub_managed());
    let access = build_access("worker-node", "full-peer");
    let full = Peer {
        node_id: "full-peer".into(),
        name: "Travel Mac".into(),
    };
    for (kind, thread, reason) in [
        ("rewind_branch", "thr-bot", "not_available"),
        ("switch_branch", "thr-bot", "not_available"),
        ("rewind_branch", "thr-user", "invalid_request"),
    ] {
        let request: PeerRpcRequest = serde_json::from_value(json!({
            "reqId": kind,
            "body": {"op": "ui_thread_control", "frame": {
                "type": kind, "reqId": "r", "clientRequestId": format!("{kind}-{thread}"),
                "threadId": thread, "targetRunId": "run-gone"
            }}
        }))
        .unwrap();
        let response = handle_peer_rpc_with_access(&host, &full, request, Some(&access)).await;
        let reply: crate::api::CommandReply =
            serde_json::from_value(response.value.expect("value")).unwrap();
        let refused = reply.unwrap_err();
        assert_eq!(
            refused.reason, reason,
            "{kind} {thread}: {}",
            refused.message
        );
        if thread == "thr-bot" {
            assert!(
                refused.message.contains("on its own machine"),
                "{}",
                refused.message
            );
        }
    }
    host.shutdown().await;
}

/// Moved from goat2-host-control-runtime (`decommission/stages.rs`) with the RPC body it calls.
#[tokio::test]
async fn peer_forget_and_teardown_require_settings_access() {
    let (host, _dir) = goat2_host_core::core::test_hosts::make_host().await;
    let peer = goat2_host_peer::peer::Peer {
        node_id: "other".into(),
        name: "other".into(),
    };
    for body in [
        PeerRpcBody::MachineForget {
            device_id: "second".into(),
        },
        PeerRpcBody::MachineDecommission {
            step: goat2_host_peer::rpc::MachineDecommissionStep::Plan,
            confirm_device_id: "second".into(),
            request: Default::default(),
        },
    ] {
        let response = handle_peer_rpc_body(&host, &peer, "denied".into(), body, None).await;
        assert_eq!(response.error.unwrap().code, ErrorCode::PermissionDenied);
    }
    host.shutdown().await;
}
