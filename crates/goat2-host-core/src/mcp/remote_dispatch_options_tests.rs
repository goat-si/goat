//! The new-thread options another machine reads: which projects offer a worktree, and what that costs.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{ClientFrame, ProjectText};
use goat2_host_peer::peer::PeerRole;
use goat2_host_peer::rpc::{PeerRpcBody, PeerRpcRequest};

use super::*;
use crate::api::WsHost;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;
use crate::worktree::git::spawn_log;

fn git(dir: &Path, args: &[&str]) {
    let done = goat2_host_testkit::git()
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(done.success(), "git {args:?}");
}

#[tokio::test]
async fn a_second_new_thread_options_request_starts_no_git() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    let (repo, plain) = (projects.join("repo"), projects.join("plain"));
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&plain).unwrap();
    git(&repo, &["init", "-q"]);
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "t".into(),
            dir.path().display().to_string(),
        ),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    for (id, root) in [("repo", &repo), ("plain", &plain)] {
        host.command(ClientFrame::CreateProject {
            req_id: id.into(),
            client_request_id: id.into(),
            title: ProjectText::parse(id).unwrap(),
            workspace_root: Some(ProjectText::parse(&root.to_string_lossy()).unwrap()),
            create_workspace_root_if_missing: None,
            default_model_selection: None,
            scripts: None,
            machine: None,
        })
        .await
        .unwrap();
    }
    let access = PeerAccess::new("self-host");
    access.set_members(BTreeSet::from(["self-host".to_owned(), "peer".to_owned()]));
    access.set_member_role("peer", PeerRole::Peer);
    let peer = Peer {
        node_id: "peer".into(),
        name: "peer".into(),
    };
    // How many projects offer a worktree, and the git processes the options started.
    let ask = async || {
        let started = || {
            let all = spawn_log::under_by(&projects);
            all.iter()
                .filter(|(op, _)| *op == "new_thread_options")
                .count()
        };
        let before = started();
        let request = PeerRpcRequest::new("options", PeerRpcBody::UiNewThreadOptions {});
        let reply = handle_peer_rpc_with_access(&host, &peer, request, Some(&access)).await;
        assert!(reply.ok, "{reply:?}");
        let value = reply.value.unwrap();
        (
            value["worktreeProjectIds"].as_array().unwrap().len(),
            started() - before,
        )
    };
    let first = ask().await;
    let second = ask().await;
    println!(
        "git processes: first options request {}, second {}",
        first.1, second.1
    );
    assert_eq!(
        (first.0, second.0),
        (1, 1),
        "only the repository offers one"
    );
    assert_eq!(second.1, 0, "the second request started git again");
    // A project that becomes a repository offers a worktree at once.
    git(&plain, &["init", "-q"]);
    assert_eq!(ask().await, (2, 1));
    host.shutdown().await;
}
