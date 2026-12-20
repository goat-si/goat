//! `repo.map` with `host` (Pen 2): a full peer maps a thread's workspace on the owning machine, a
//! worker member only the threads it launched there, a thread must be named, and an owning machine
//! that does not advertise the path gets nothing (`remote_outdated`).

use std::sync::Arc;

use goat2_contracts::{RuntimeMode, ThreadId, ThreadKind};
use serde_json::{Value, json};

use super::symmetry_tests::{
    Bound, FULL, Loop, ORIGIN_THREAD, WORKER, access, active, caller, open_host, peer, reason,
};
use super::*;
use crate::api::SurfaceResult;
use crate::core::Host;
use crate::mcp::remote_dispatch::handle_remote_surface;

/// The capability an owning machine advertises when it serves `repo.map` (thread-scoped).
const REPO_MAP_CAPABILITY: &str = "remote_dispatch.repo_map/1";
/// The capability an owning machine advertises when it serves `repo.map` with `projectId` or
/// external absolute `path`.
const REPO_MAP_EXTERNAL_CAPABILITY: &str = "remote_dispatch.repo_map_external/1";

fn thread_in(host: &Host, id: &str, cwd: &std::path::Path) -> ThreadId {
    crate::core::commands::create_thread(
        host,
        Some(ThreadId::new(id.to_owned())),
        crate::core::commands::NewThread {
            kind: ThreadKind::User,
            title: id.into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: crate::core::commands::engine_config(
                &goat2_contracts::ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6.1-terra".into(),
                    options: None,
                },
                RuntimeMode::FullAccess,
                cwd.display().to_string(),
            ),
            project_id: None,
        },
    )
    .unwrap()
    .id
}

fn value(result: &SurfaceResult) -> &Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("{other:?}"),
    }
}

fn repo() -> tempfile::TempDir {
    let repo = {
        #[cfg(unix)]
        if goat2_host_ports::mcp::repo_map_policy::is_goat_home_data_path(&std::env::temp_dir()) {
            tempfile::tempdir_in("/tmp").unwrap()
        } else {
            tempfile::tempdir().unwrap()
        }
        #[cfg(not(unix))]
        {
            tempfile::tempdir().unwrap()
        }
    };
    std::fs::create_dir_all(repo.path().join("src")).unwrap();
    std::fs::write(
        repo.path().join("src/engine.rs"),
        "pub struct RemoteEngine;\npub fn boot() -> RemoteEngine { RemoteEngine }\n",
    )
    .unwrap();
    std::fs::write(
        repo.path().join("src/user.rs"),
        "pub fn use_remote() -> RemoteEngine { boot() }\n",
    )
    .unwrap();
    std::fs::write(repo.path().join(".env"), "TOKEN=remote-env-secret\n").unwrap();
    repo
}

#[tokio::test]
async fn a_full_peer_maps_a_thread_there_a_worker_does_not() {
    let (dir, repo) = (tempfile::tempdir().unwrap(), repo());
    let host = open_host(dir.path(), "m-here").await;
    host.set_peer_dialer(Arc::new(Bound));
    let t = thread_in(&host, "thr_repo_map", repo.path());
    let surface = |node: &'static str, args: Value| {
        let host = host.clone();
        async move {
            handle_remote_surface(
                &host,
                &peer(node),
                caller(),
                None,
                "repo.map".into(),
                args,
                Some(&access()),
            )
            .await
        }
    };
    let mapped = surface(FULL, json!({"threadId": t, "budgetTokens": 256})).await;
    let map = value(&mapped)["map"].as_str().unwrap().to_owned();
    assert!(map.contains("src/engine.rs:"), "{map}");
    assert!(!map.contains("remote-env-secret"));
    assert_eq!(
        reason(&surface(WORKER, json!({"threadId": t})).await),
        "not_authorized"
    );
    // A thread is named; no third machine; projectId stays on this machine.
    for args in [
        json!({}),
        json!({"threadId": t, "host": "m-c"}),
        json!({"threadId": t, "projectId": "p"}),
    ] {
        assert_eq!(
            reason(&surface(FULL, args.clone()).await),
            "invalid_params",
            "{args}"
        );
    }
    host.shutdown().await;
}

#[tokio::test]
async fn host_maps_another_machines_thread_and_an_older_one_gets_nothing() {
    let (dir_a, dir_b, repo) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        repo(),
    );
    let caller_host = open_host(dir_a.path(), FULL).await;
    let owner = open_host(dir_b.path(), "m-here").await;
    owner.set_peer_dialer(Arc::new(Bound));
    let target = thread_in(&owner, "thr_target_map", repo.path());
    let me = thread_in(&caller_host, ORIGIN_THREAD, dir_a.path());
    let me = active(&caller_host, &me);
    let all: Vec<String> = goat2_host_peer::peer::MESH_CAPABILITIES
        .iter()
        .map(|c| (*c).to_owned())
        .collect();
    assert!(all.iter().any(|c| c == REPO_MAP_CAPABILITY), "{all:?}");
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    caller_host.set_peer_dialer(Arc::new(Loop {
        receiver: owner.clone(),
        access: access(),
        caps: all.clone(),
        seen: seen.clone(),
    }));
    let call = |args: Value| {
        let (host, me) = (caller_host.clone(), me.clone());
        async move { surface_with_host(&host, &me, "repo.map", &args).await }
    };

    let mapped =
        call(json!({"threadId": target, "host": "m-here", "focusIdents": ["RemoteEngine"]}))
            .await
            .unwrap();
    assert!(
        value(&mapped)["map"]
            .as_str()
            .unwrap()
            .starts_with("src/engine.rs:"),
        "{mapped:?}"
    );
    let frames = seen.lock().unwrap().clone();
    assert!(
        !frames.is_empty()
            && frames
                .iter()
                .all(|f| f["body"]["op"] == "surface_read"
                    && f["body"]["args"].get("host").is_none()),
        "{frames:?}"
    );
    // Without host the call runs here; without a thread it is refused before anything is sent.
    assert!(call(json!({"threadId": target})).await.is_none());
    let before = seen.lock().unwrap().len();
    assert_eq!(
        reason(
            &call(json!({"host": "m-here", "path": "src"}))
                .await
                .unwrap()
        ),
        "invalid_params"
    );
    assert_eq!(seen.lock().unwrap().len(), before, "nothing was sent");

    // An owning machine without the capability (it still serves workspace.*): remote_outdated.
    let older: Vec<String> = all
        .into_iter()
        .filter(|c| c != REPO_MAP_CAPABILITY)
        .collect();
    let seen_old = Arc::new(std::sync::Mutex::new(Vec::new()));
    caller_host.set_peer_dialer(Arc::new(Loop {
        receiver: owner.clone(),
        access: access(),
        caps: older,
        seen: seen_old.clone(),
    }));
    let outdated = call(json!({"threadId": target, "host": "m-here"}))
        .await
        .unwrap();
    assert_eq!(reason(&outdated), "remote_outdated");
    assert!(seen_old.lock().unwrap().is_empty());
    caller_host.shutdown().await;
    owner.shutdown().await;
}

#[tokio::test]
async fn remote_repo_map_supports_project_id_and_abs_path_for_full_peers_only() {
    let (dir_a, dir_b, proj_repo, ext_repo) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        repo(),
        repo(),
    );
    std::fs::write(
        proj_repo.path().join("src/proj.rs"),
        "pub struct RemoteProjectHub;\n",
    )
    .unwrap();
    std::fs::write(
        ext_repo.path().join("src/ext.rs"),
        "pub struct RemoteExternalRepo;\n",
    )
    .unwrap();

    let caller_host = open_host(dir_a.path(), FULL).await;
    let owner = open_host(dir_b.path(), "m-here").await;
    owner.set_peer_dialer(Arc::new(Bound));
    let proj_id = goat2_contracts::ProjectId::new("proj_remote");
    owner
        .forge_state()
        .projects()
        .as_ref()
        .unwrap()
        .create(crate::projects::ProjectCreate {
            project_id: proj_id.clone(),
            title: goat2_contracts::ProjectText::parse("RemoteProj").unwrap(),
            workspace_root: proj_repo.path().display().to_string(),
            create_workspace_root_if_missing: false,
            scripts: None,
            key: None,
        })
        .unwrap();
    let target = thread_in(&owner, "thr_target_map2", proj_repo.path());

    // Direct owning-side checks: full peer succeeds for projectId & external abs path, worker is
    // refused (not_authorized), and secret/system paths are strictly blocked even for full peer.
    let surface = |node: &'static str, args: Value| {
        let host = owner.clone();
        async move {
            handle_remote_surface(
                &host,
                &peer(node),
                caller(),
                None,
                "repo.map".into(),
                args,
                Some(&access()),
            )
            .await
        }
    };
    let proj_map = surface(FULL, json!({"projectId": proj_id, "budgetTokens": 256})).await;
    let proj_text = value(&proj_map)["map"].as_str().unwrap();
    assert!(proj_text.contains("RemoteProjectHub"), "{proj_text}");
    assert!(!proj_text.contains("remote-env-secret"), "{proj_text}");

    let ext_map = surface(
        FULL,
        json!({"path": ext_repo.path().display().to_string(), "budgetTokens": 256}),
    )
    .await;
    let ext_text = value(&ext_map)["map"].as_str().unwrap();
    assert!(ext_text.contains("RemoteExternalRepo"), "{ext_text}");
    assert!(!ext_text.contains("remote-env-secret"), "{ext_text}");

    // Worker peer is strictly refused for BOTH projectId and external abs path.
    assert_eq!(
        reason(&surface(WORKER, json!({"projectId": proj_id})).await),
        "not_authorized"
    );
    assert_eq!(
        reason(
            &surface(
                WORKER,
                json!({"path": ext_repo.path().display().to_string()})
            )
            .await
        ),
        "not_authorized"
    );
    // Secret/system paths are strictly blocked even for a full peer.
    assert_eq!(
        reason(&surface(FULL, json!({"path": "/etc"})).await),
        "sensitive_path_blocked"
    );

    // Calling-side end-to-end: full-access caller reaches projectId & abs path; ApprovalRequired
    // caller is refused BEFORE anything is sent for abs path; older peer lacking v2 cap answers
    // remote_outdated for projectId/abs path while threadId still works!
    let all: Vec<String> = goat2_host_peer::peer::MESH_CAPABILITIES
        .iter()
        .map(|c| (*c).to_owned())
        .collect();
    assert!(all.iter().any(|c| c == REPO_MAP_EXTERNAL_CAPABILITY));
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    caller_host.set_peer_dialer(Arc::new(Loop {
        receiver: owner.clone(),
        access: access(),
        caps: all.clone(),
        seen: seen.clone(),
    }));
    let full_me = active(
        &caller_host,
        &thread_in(&caller_host, ORIGIN_THREAD, dir_a.path()),
    );
    let got_proj = surface_with_host(
        &caller_host,
        &full_me,
        "repo.map",
        &json!({"host": "m-here", "projectId": proj_id}),
    )
    .await
    .unwrap();
    assert!(
        value(&got_proj)["map"]
            .as_str()
            .unwrap()
            .contains("RemoteProjectHub")
    );
    let got_ext = surface_with_host(
        &caller_host,
        &full_me,
        "repo.map",
        &json!({"host": "m-here", "path": ext_repo.path().display().to_string()}),
    )
    .await
    .unwrap();
    assert!(
        value(&got_ext)["map"]
            .as_str()
            .unwrap()
            .contains("RemoteExternalRepo")
    );

    // ApprovalRequired thread on calling machine is refused BEFORE sending remote abs path.
    let approval_tid = crate::core::commands::create_thread(
        &caller_host,
        Some(ThreadId::new("thr_caller_approval")),
        crate::core::commands::NewThread {
            kind: ThreadKind::User,
            title: "approval".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: crate::core::commands::engine_config(
                &goat2_contracts::ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6.1-terra".into(),
                    options: None,
                },
                RuntimeMode::ApprovalRequired,
                dir_a.path().display().to_string(),
            ),
            project_id: None,
        },
    )
    .unwrap()
    .id;
    let approval_me = active(&caller_host, &approval_tid);
    let before = seen.lock().unwrap().len();
    let refused_ext = surface_with_host(
        &caller_host,
        &approval_me,
        "repo.map",
        &json!({"host": "m-here", "path": ext_repo.path().display().to_string()}),
    )
    .await
    .unwrap();
    assert_eq!(reason(&refused_ext), "workspace_path_outside_root");
    assert_eq!(seen.lock().unwrap().len(), before, "nothing sent on wire");

    // Older peer advertising only v1 repo_map (not repo_map_external): threadId works,
    // projectId and abs path answer remote_outdated with nothing sent.
    let v1_only: Vec<String> = all
        .into_iter()
        .filter(|c| c != REPO_MAP_EXTERNAL_CAPABILITY)
        .collect();
    let seen_v1 = Arc::new(std::sync::Mutex::new(Vec::new()));
    caller_host.set_peer_dialer(Arc::new(Loop {
        receiver: owner.clone(),
        access: access(),
        caps: v1_only,
        seen: seen_v1.clone(),
    }));
    assert_eq!(
        reason(
            &surface_with_host(
                &caller_host,
                &full_me,
                "repo.map",
                &json!({"host": "m-here", "projectId": proj_id}),
            )
            .await
            .unwrap()
        ),
        "remote_outdated"
    );
    assert_eq!(
        reason(
            &surface_with_host(
                &caller_host,
                &full_me,
                "repo.map",
                &json!({"host": "m-here", "path": ext_repo.path().display().to_string()}),
            )
            .await
            .unwrap()
        ),
        "remote_outdated"
    );
    assert!(seen_v1.lock().unwrap().is_empty());
    let still_ok = surface_with_host(
        &caller_host,
        &full_me,
        "repo.map",
        &json!({"host": "m-here", "threadId": target}),
    )
    .await
    .unwrap();
    assert!(
        value(&still_ok)["map"]
            .as_str()
            .unwrap()
            .contains("RemoteProjectHub")
    );

    caller_host.shutdown().await;
    owner.shutdown().await;
}
