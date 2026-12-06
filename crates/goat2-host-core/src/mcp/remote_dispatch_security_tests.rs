//! Security regression tests for P0-1 peer RPC capability enforcement, fail-closed `PeerAccess`
//! checks across all 12 privileged UI/fleet handlers, and `UiListRefs` workspace confinement.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{
    ClientFrame, MachineRef, ModelSelection, ProjectText, ProviderInstanceId, RuntimeMode, ThreadId,
};
use goat2_host_peer::peer::PeerRole;
use goat2_host_peer::rpc::{
    PeerRpcBody, PeerRpcRequest, UiAttachmentMeta, UiListRefsRequest, UiStartRequest,
};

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
                    request: UiStartRequest {
                        client_request_id: "cid-ui-start".into(),
                        title: Some("Escalated User Thread".into()),
                        model_selection: ModelSelection {
                            instance_id: "codex".into(),
                            model: "default".into(),
                            options: None,
                        },
                        runtime_mode: Some(RuntimeMode::FullAccess),
                        interaction_mode: None,
                        cwd: Some(cwd.to_owned()),
                        text: Some("escalate".into()),
                        project_id: None,
                        workspace_strategy: None,
                    },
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
            "ui_attachment_offer",
            PeerRpcRequest::new(
                "req-att-offer",
                PeerRpcBody::UiAttachmentOffer {
                    thread_id: thread_id.clone(),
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
                    thread_id,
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
