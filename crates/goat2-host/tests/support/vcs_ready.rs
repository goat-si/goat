//! Establish delivery on both live VCS subscriptions before testing one-shot changes.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn observe(
    ws: &mut Socket,
    milestone: &str,
    mut probe: impl FnMut(),
    matches: impl Fn(&Value) -> bool,
) -> Value {
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => probe(),
                msg = ws.next() => {
                    match msg.expect("VCS socket open").expect("VCS socket readable") {
                        Message::Text(text) => {
                            let frame = serde_json::from_str(&text).unwrap();
                            if matches(&frame) {
                                return frame;
                            }
                        }
                        Message::Close(_) => panic!("VCS socket closed waiting for {milestone}"),
                        _ => {}
                    }
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {milestone}"))
}

pub(super) async fn wait_live(
    ws: &mut Socket,
    repo: &Path,
    probe_path: &str,
    status_sub: &str,
    branch_sub: &str,
) -> u64 {
    // A metadata notification alone does not prove the nested worktree watch delivers.
    let path = repo.join(probe_path);
    let original = std::fs::read(&path).unwrap();
    let is_status = |v: &Value| {
        v["type"] == "vcs_status_changed"
            && v["subId"] == status_sub
            && v["status"]["refName"] == "main"
    };
    let mut sequence = 0;
    let dirty = observe(
        ws,
        "nested probe in worktree status",
        || {
            sequence += 1;
            std::fs::write(&path, format!("{sequence}\n")).unwrap();
        },
        |v| {
            is_status(v)
                && v["status"]["workingTree"]["files"]
                    .as_array()
                    .is_some_and(|files| files.iter().any(|f| f["path"] == probe_path))
        },
    )
    .await;
    let dirty_revision = dirty["revision"].as_u64().unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .current_dir(repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    };
    git(&["branch", "vcs-ready-probe"]);
    let branch_is = |v: &Value, name: &str| {
        v["type"] == "vcs_branch_changed" && v["subId"] == branch_sub && v["refName"] == name
    };
    observe(
        ws,
        "probe branch",
        || git(&["checkout", "-q", "vcs-ready-probe"]),
        |v| branch_is(v, "vcs-ready-probe"),
    )
    .await;
    git(&["checkout", "-q", "main"]);
    observe(ws, "restored main branch", || {}, |v| branch_is(v, "main")).await;

    std::fs::write(path, original).unwrap();
    let clean = observe(
        ws,
        "clean main after probe restoration",
        || {},
        |v| {
            is_status(v)
                && v["revision"]
                    .as_u64()
                    .is_some_and(|rev| rev > dirty_revision)
                && v["status"]["hasWorkingTreeChanges"] == false
        },
    )
    .await;
    clean["revision"].as_u64().unwrap()
}
