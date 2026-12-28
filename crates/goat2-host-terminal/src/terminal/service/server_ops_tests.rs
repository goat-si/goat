//! The terminals of project servers are nobody's but the project's.

use std::collections::HashSet;

use serde_json::json;

use super::super::fake_core::{FakeCore, record};
use super::*;

fn service(core: &FakeCore, data: &std::path::Path) -> TerminalService {
    TerminalService::new(TerminalConfig {
        data_dir: data.to_path_buf(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 100,
        history_bytes: 10_000,
    })
}

fn server_labels(data: &std::path::Path) -> serde_json::Value {
    json!({
        LABEL_DATA: data.display().to_string(),
        LABEL_ROLE: ROLE_PROJECT_SERVER,
        LABEL_SERVER_ID: "srv_1",
        LABEL_PROJECT: "prj_1",
        LABEL_CREATOR_THREAD: "thr_gone",
    })
}

/// Also one that carries a thread by mistake, and one in a worktree that is gone.
#[tokio::test]
async fn no_cleanup_of_threads_or_folders_ends_a_server() {
    let dir = tempfile::tempdir().unwrap();
    let mut mislabelled = server_labels(dir.path());
    mislabelled[LABEL_THREAD] = json!("thr_gone");
    let mut missing_folder = record("t3", server_labels(dir.path()), "live");
    missing_folder["cwd"] = json!(dir.path().join("worktrees/app/gone"));
    let orphan = json!({LABEL_DATA: dir.path().display().to_string(), LABEL_THREAD: "thr_gone"});
    let core = FakeCore::start(vec![
        record("t1", server_labels(dir.path()), "live"),
        record("t2", mislabelled, "live"),
        missing_folder,
        record("t4", orphan, "live"),
    ])
    .await;
    let terminals = service(&core, dir.path());
    assert_eq!(terminals.reap_orphan_terminals(|_| false).await.unwrap(), 1);
    terminals.close_thread("thr_gone").await.unwrap();
    assert_eq!(
        terminals
            .close_under_path(std::path::Path::new("/tmp"))
            .await
            .unwrap(),
        0
    );
    assert!(terminals.list("thr_gone").await.unwrap().is_empty());
    for address in ["t1", "t2"] {
        assert!(matches!(
            terminals.close(address).await,
            Err(TerminalError::NotOwned(_))
        ));
        assert!(matches!(
            terminals.record(address).await,
            Err(TerminalError::NotOwned(_))
        ));
    }
    let log = core.log();
    let ended = |address: &str| {
        log.iter()
            .any(|line| *line == format!("kill {address}") || *line == format!("rm {address}"))
    };
    assert_eq!(
        ["t1", "t2", "t3", "t4"].map(ended),
        [false, false, false, true],
        "{log:?}"
    );
}

#[tokio::test]
async fn only_this_hosts_servers_are_listed_and_ended() {
    let dir = tempfile::tempdir().unwrap();
    let mut foreign = server_labels(dir.path());
    foreign[LABEL_DATA] = json!("/another/host");
    let core = FakeCore::start(vec![
        record("t1", server_labels(dir.path()), "live"),
        record("t2", foreign, "live"),
        record("t3", json!({}), "live"),
    ])
    .await;
    let terminals = service(&core, dir.path());
    let mut servers = terminals.server_terminals().await.unwrap().unwrap();
    assert_eq!(servers.len(), 1);
    let mut server = servers.remove(0);
    assert_eq!(
        (server.address.as_str(), server.server_id.as_str()),
        ("t1", "srv_1")
    );
    let seen = HashSet::new();
    server.address = "t2".into();
    let refused = terminals
        .server_end("srv_1", Some(&server), &seen, 100)
        .await;
    assert!(matches!(refused, Err(TerminalError::NotOwned(_))));
    server.address = "t1".into();
    let end = terminals
        .server_end("srv_1", Some(&server), &seen, 100)
        .await
        .unwrap();
    assert_eq!(end.tail.as_deref(), Some("screen"));
    let log = core.log();
    let at = |wanted: &str| log.iter().position(|line| line.starts_with(wanted));
    assert!(
        at("kill t1") < at("read t1") && at("read t1") < at("rm t1"),
        "{log:?}"
    );
    assert!(at("rm t2").is_none() && at("kill t2").is_none());
    // Once it is gone there is nothing left to do.
    let again = terminals
        .server_end("srv_1", Some(&server), &seen, 100)
        .await
        .unwrap();
    assert_eq!(again, ServerEnd::default());
}

/// A process id that was given to another process is not signalled.
#[tokio::test]
async fn a_reused_process_id_is_left_alone() {
    let mut child = std::process::Command::new("sleep")
        .arg("600")
        .spawn()
        .unwrap();
    let mut seen = SeenProcess::now(child.id()).unwrap();
    assert!(seen.is_running());
    seen.start += 1;
    assert!(!seen.is_running());
    let dir = tempfile::tempdir().unwrap();
    let core = FakeCore::start(Vec::new()).await;
    let end = service(&core, dir.path())
        .server_end("srv_none", None, &HashSet::from([seen]), 100)
        .await;
    assert!(end.is_ok());
    assert!(child.try_wait().unwrap().is_none(), "it still runs");
    child.kill().unwrap();
    child.wait().unwrap();
}
