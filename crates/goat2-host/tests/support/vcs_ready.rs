//! Live VCS subscriptions and forge fixtures for the local and remote panels.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{PullRequestChecksState, PullRequestState, PullRequestSummary};
use goat2_host::core::Host;
use goat2_host::forge::host::ForgePollCadence;
use goat2_host::forge::protocol::{PullRequestCheck, PullRequestDetail};
use serde_json::Value;
use std::num::NonZeroU32;
use std::sync::Arc;
use tokio::net::TcpStream;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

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

pub async fn wait_live(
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

pub fn open_pr(number: u32, title: &str, branch: &str, at: &str) -> PullRequestSummary {
    PullRequestSummary {
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: NonZeroU32::new(number).unwrap(),
        url: format!("https://github.com/owner/repo/pull/{number}"),
        state: PullRequestState::Open,
        title: title.into(),
        head_branch: branch.into(),
        base_branch: "main".into(),
        is_draft: false,
        updated_at: Some(at.into()),
        synced_at: at.into(),
        author: None,
        additions: None,
        deletions: None,
        changed_files: None,
        review_decision: None,
        checks_state: None,
        mergeability: None,
        rebase_required: None,
        labels: None,
        viewer_review_requested: None,
        merged_at: None,
        closed_at: None,
        watching: None,
    }
}

pub fn checked_pr(
    summary: PullRequestSummary,
    checks_state: PullRequestChecksState,
    check_status: &str,
    description: &str,
    body: &str,
    changes: (u32, u32),
) -> PullRequestDetail {
    PullRequestDetail {
        merge_queue: None,
        merge_queue_removal: None,
        merge_state_status: None,
        behind_by: None,
        closing_issues: None,
        maintainer_can_modify: None,
        can_edit_maintainer_edits: None,
        summary: PullRequestSummary {
            additions: Some(changes.0),
            deletions: Some(changes.1),
            changed_files: Some(1),
            checks_state: Some(checks_state),
            ..summary
        },
        body: Some(body.into()),
        head_sha: Some("deadbeef".into()),
        reviewers: None,
        checks: Some(vec![PullRequestCheck {
            name: "ci/rust".into(),
            status: check_status.into(),
            description: Some(description.into()),
            url: Some("https://github.com/owner/repo/runs/1".into()),
            required: Some(true),
            placeholder: None,
        }]),
        merge_capabilities: None,
    }
}

pub async fn serve(host: Host) -> (Host, Socket, tokio::task::JoinHandle<()>) {
    let app = goat2_host::ws::router(Arc::new(host.clone()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ui-secret"))
        .await
        .unwrap();
    (host, ws, server)
}

pub fn slow_poll() -> ForgePollCadence {
    ForgePollCadence {
        open_interval: Duration::from_secs(600),
        checks_pending_interval: Duration::from_secs(600),
        merged_interval: Duration::from_secs(600),
    }
}

pub async fn send_json(ws: &mut Socket, value: Value) {
    ws.send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}
