//! Lane goat2_p1_delegation_delivery, row P1-01.7: a delegated task whose workspace preparation
//! fails, and is then retried, on another machine.

use super::delegation_delivery::{connect, make_peer_at, remote_task};
use super::*;

fn git_in(dir: &std::path::Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=GOAT test",
            "-c",
            "user.email=test@goat.invalid",
        ])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn inputs_matching(host: &Host, tid: &ThreadId, pred: impl Fn(&str) -> bool) -> Vec<u64> {
    host.store()
        .read_after(tid, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(input) if pred(&input.text) => Some(line.seq),
            _ => None,
        })
        .collect()
}

/// P1-01.7 (GOAT 1 #3971, fixed by GOAT 1 PR #4031): a task delegated to another machine whose
/// worktree preparation fails tells the origin it failed and that it can be retried; when a Retry
/// on that machine then succeeds, the origin is told of the success after the failure, and the
/// failure is delivered once.
#[tokio::test]
async fn remote_task_preparation_failure_and_retried_success_both_reach_the_origin() {
    let peer_a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let peer_b = make_peer("peer-b", &["peer-a", "peer-b"], manual_script()).await;
    connect(&peer_a, &peer_b);
    let (coord_id, coord_caller) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "coord-prep-retry",
        "Origin Coord",
        RuntimeMode::Auto,
    )
    .await;
    // A repository with no commit yet: its HEAD cannot be the base of a worktree.
    let repo_dir = tempfile::tempdir().unwrap();
    let repo = repo_dir.path().to_path_buf();
    git_in(&repo, &["init", "-q", "-b", "main"]);

    let mut args = remote_task("Work in a worktree", "remote-prep-retry");
    args.cwd = Some(repo.to_string_lossy().into_owned());
    args.isolation = Some(goat2_contracts::ThreadStartMcpIsolation::Worktree);
    let task = unwrap_ok(peer_a.host.mcp().task_create(&coord_caller, args).await);
    let task_tid = ThreadId::new(task["threadId"].as_str().unwrap().to_owned());

    let start = Instant::now();
    while peer_b
        .host
        .store()
        .card(&task_tid)
        .and_then(|c| c.workspace)
        .and_then(|w| w.preparation)
        != Some(goat2_contracts::WorktreePreparation::Failed)
    {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "the worktree preparation on peer-b fails"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let failure = wait_for_log_matching(&peer_a.host, &coord_id, "preparation failure", |t| {
        t.contains(task_tid.as_str()) && t.contains("Workspace preparation failed")
    })
    .await;
    assert!(
        failure.contains("]: failed (observed by GOAT)"),
        "{failure}"
    );
    assert!(failure.contains("Retry"), "{failure}");

    git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    peer_b
        .host
        .command(ClientFrame::RetryThread {
            machine: None,
            skip_setup: None,
            expected_run_id: None,
            req_id: "retry-prep".into(),
            client_request_id: "retry-prep-1".into(),
            thread_id: task_tid.clone(),
        })
        .await
        .unwrap();
    wait_for_active_caller(&peer_b.host, &peer_b.fake, &task_tid).await;
    peer_b.fake.finish_turn(&task_tid, "Done after retry");
    wait_for_log_matching(&peer_a.host, &coord_id, "success after retry", |t| {
        t.contains("]: completed (observed by GOAT)") && t.contains("> Done after retry")
    })
    .await;

    let failures = inputs_matching(&peer_a.host, &coord_id, |t| {
        t.contains("Workspace preparation failed")
    });
    let successes = inputs_matching(&peer_a.host, &coord_id, |t| {
        t.contains("> Done after retry")
    });
    assert_eq!(failures.len(), 1, "the failure is delivered once");
    assert_eq!(successes.len(), 1, "the success is delivered once");
    assert!(
        failures[0] < successes[0],
        "the success comes after the failure"
    );

    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}

/// P1-01.7, local half (GOAT 1 #3636 / #3964): a delegated child on this machine whose worktree
/// preparation fails tells its parent, which otherwise waits for a run that never starts. The child
/// stays one of the parent's running children (it holds its task until Retry), so a Retry's run
/// is reported, also when a restart cuts it, and a restart while it waits does not tell the
/// parent twice.
#[tokio::test]
async fn local_task_preparation_failure_reaches_the_parent() {
    local_preparation_case(false).await;
}

/// Review of slice 3: a restart during the retried run still reports the child to its parent.
#[tokio::test]
async fn a_restart_during_a_retried_childs_run_still_reports_it() {
    local_preparation_case(true).await;
}

fn preparation_wakes(host: &Host, parent: &ThreadId, child: &ThreadId) -> usize {
    let key = format!("child-preparation:{child}:");
    host.store()
        .read_after(parent, 0)
        .unwrap()
        .into_iter()
        .filter(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.client_request_id.starts_with(&key)))
        .count()
}

fn child_reports(
    host: &Host,
    parent: &ThreadId,
    child: &ThreadId,
) -> Vec<goat2_contracts::ChildResultStatus> {
    host.store()
        .read_after(parent, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::ChildReported(r) if &r.child_thread_id == child => Some(r.status),
            _ => None,
        })
        .collect()
}

async fn eventually_true(label: &str, mut check: impl FnMut() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < Duration::from_secs(30), "{label}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn local_preparation_case(restart_during_retry: bool) {
    let dir = tempfile::tempdir().unwrap();
    let (peer, settled) = make_peer_at("peer-a", &["peer-a"], dir.path(), 1).await;
    peer.host.start(&settled).await.unwrap();
    let (coord_id, coord_caller) = create_active_thread(
        &peer.host,
        &peer.fake,
        "coord-local-prep",
        "Parent",
        RuntimeMode::Auto,
    )
    .await;
    let repo_dir = tempfile::tempdir().unwrap();
    let repo = repo_dir.path().to_path_buf();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    let mut args = remote_task("Work in a worktree here", "local-prep");
    args.target = None;
    args.cwd = Some(repo.to_string_lossy().into_owned());
    args.isolation = Some(goat2_contracts::ThreadStartMcpIsolation::Worktree);
    let task = unwrap_ok(peer.host.mcp().task_create(&coord_caller, args).await);
    let child = ThreadId::new(task["childThreadId"].as_str().unwrap().to_owned());
    // The parent's turn ends, so a wake can reach it.
    peer.fake.finish_turn(&coord_id, "delegated");
    eventually_true("the child's worktree preparation fails", || {
        peer.host
            .store()
            .card(&child)
            .and_then(|c| c.workspace)
            .and_then(|w| w.preparation)
            == Some(goat2_contracts::WorktreePreparation::Failed)
    })
    .await;
    eventually_true(
        "the parent is told that its child's preparation failed",
        || preparation_wakes(&peer.host, &coord_id, &child) == 1,
    )
    .await;
    assert!(child_reports(&peer.host, &coord_id, &child).is_empty());
    assert!(
        peer.host
            .store()
            .fold(&coord_id)
            .unwrap()
            .running_child_ids
            .contains(&child),
        "the child still holds its task for the parent"
    );

    // A restart while the child waits for Retry does not tell the parent again.
    peer.host.shutdown().await;
    peer.server.abort();
    drop(peer);
    let (peer, settled) = make_peer_at("peer-a", &["peer-a"], dir.path(), 2).await;
    peer.host.start(&settled).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(preparation_wakes(&peer.host, &coord_id, &child), 1);

    git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    peer.host
        .command(ClientFrame::RetryThread {
            machine: None,
            skip_setup: None,
            expected_run_id: None,
            req_id: "retry-local-prep".into(),
            client_request_id: "retry-local-prep-1".into(),
            thread_id: child.clone(),
        })
        .await
        .unwrap();
    wait_for_active_caller(&peer.host, &peer.fake, &child).await;
    let (peer, expected) = if restart_during_retry {
        peer.host.shutdown().await;
        peer.server.abort();
        drop(peer);
        let (peer, settled) = make_peer_at("peer-a", &["peer-a"], dir.path(), 3).await;
        assert!(
            settled.contains(&child),
            "the retried run is settled by the restart"
        );
        peer.host.start(&settled).await.unwrap();
        (
            peer,
            goat2_contracts::ChildResultStatus::InterruptedByRestart,
        )
    } else {
        peer.fake.finish_turn(&child, "child done after retry");
        (peer, goat2_contracts::ChildResultStatus::Completed)
    };
    eventually_true("the retried run's result reaches the parent", || {
        !child_reports(&peer.host, &coord_id, &child).is_empty()
    })
    .await;
    assert_eq!(child_reports(&peer.host, &coord_id, &child), vec![expected]);
    assert_eq!(preparation_wakes(&peer.host, &coord_id, &child), 1);
    peer.host.shutdown().await;
}
