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

/// The capability an owning machine advertises when it serves `repo.map`.
const REPO_MAP_CAPABILITY: &str = "remote_dispatch.repo_map/1";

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
    let repo = tempfile::tempdir().unwrap();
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
