//! Lane goat2_resend_missing_worktree_mcp (owner 2026-12-05): an agent answers a thread's "The
//! engine could not start. Retry or drop?" over MCP (thread.resend, with host on the machine that
//! owns it), a Resend restores a removed worktree before the engine starts, and archiving drops an
//! open Retry or drop.

use super::delegation_delivery::{connect, remote_task};
use super::*;

const SPAWN_FAILED: &str = "spawn codex: the working folder cannot be used on this machine: No such file or directory (os error 2)";
const START_FAILED: &str = "The engine could not start. Retry or drop?";

fn failing() -> FakeScript {
    FakeScript {
        fail_start: Some(SPAWN_FAILED.into()),
        ..manual_script()
    }
}

fn resend_args(
    tid: &ThreadId,
    host: Option<&str>,
    choice: &str,
    key: &str,
) -> goat2_host::api::ThreadResendArgs {
    let mut value =
        serde_json::json!({ "threadId": tid, "choice": choice, "clientRequestId": key });
    if let Some(host) = host {
        value["host"] = serde_json::json!(host);
    }
    serde_json::from_value(value).unwrap()
}

fn open_hold(host: &Host, tid: &ThreadId) -> Option<goat2_contracts::RequestOpened> {
    host.store()
        .fold(tid)
        .unwrap()
        .open_requests
        .into_iter()
        .find(|r| r.kind == RequestKind::Resend)
}

fn runs_started(host: &Host, tid: &ThreadId) -> usize {
    host.store()
        .read_after(tid, 0)
        .unwrap()
        .into_iter()
        .filter(|l| matches!(l.event, LogEvent::RunStarted(_)))
        .count()
}

async fn until(label: &str, mut check: impl FnMut() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < Duration::from_secs(30), "{label}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn git_in(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=GOAT test",
            "-c",
            "user.email=test@goat.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A thread launched on peer-b from coord whose engine cannot start: peer-b holds its message
/// behind Retry or drop.
async fn remote_failed_start(
    a: &PeerNodeHarness,
    b: &PeerNodeHarness,
    coord: &Caller,
    key: &str,
) -> ThreadId {
    b.fake.set_script(failing());
    let launched = unwrap_ok(
        a.host
            .mcp()
            .thread_launch(
                coord,
                ThreadLaunchArgs {
                    capabilities: None,
                    title: format!("Remote {key}"),
                    host: Some("peer-b".into()),
                    project_id: None,
                    cwd: Some("/tmp".into()),
                    scratch: Some(true),
                    generate_title: None,
                    model_selection: None,
                    runtime_mode: None,
                    interaction_mode: None,
                    workspace_strategy: None,
                    message: Some("Work".into()),
                    notify_on_completion: Some(false),
                    linked: None,
                    report_delivery: None,
                    client_request_id: Some(key.into()),
                    bot_work_kind: None,
                    attachments: None,
                    parent_thread_id: None,
                    job_id: None,
                    job_key: None,
                    session_key: None,
                    job_title: None,
                    agent: None,
                },
            )
            .await,
    );
    let tid = ThreadId::new(launched["threadId"].as_str().unwrap().to_owned());
    until("Retry or drop opens on peer-b", || {
        open_hold(&b.host, &tid).is_some_and(|h| h.summary == START_FAILED)
    })
    .await;
    tid
}

/// The lane case of 2026-12-05: a worktree task on peer-b whose engine could not start, whose
/// worktree a sweep then removed. The coordinator's thread.resend with host restores the worktree
/// at its recorded path from its branch, and the run starts there; the thread says so.
#[tokio::test]
async fn resend_with_host_restores_the_removed_worktree_and_the_run_starts() {
    let a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let b = make_peer("peer-b", &["peer-a", "peer-b"], manual_script()).await;
    connect(&a, &b);
    let (_, coord) = create_active_thread(
        &a.host,
        &a.fake,
        "rs-wt-coord",
        "Coordinator",
        RuntimeMode::Auto,
    )
    .await;
    let repo_dir = tempfile::tempdir().unwrap();
    let repo = repo_dir.path().canonicalize().unwrap();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);

    b.fake.set_script(failing());
    let mut args = remote_task("Work in a worktree", "rs-wt-task");
    args.cwd = Some(repo.to_string_lossy().into_owned());
    args.isolation = Some(goat2_contracts::ThreadStartMcpIsolation::Worktree);
    let task = unwrap_ok(a.host.mcp().task_create(&coord, args).await);
    let tid = ThreadId::new(task["threadId"].as_str().unwrap().to_owned());
    until(
        "the engine start on peer-b fails behind Retry or drop",
        || open_hold(&b.host, &tid).is_some(),
    )
    .await;
    let workspace = b.host.store().card(&tid).unwrap().workspace.unwrap();
    let wt = std::path::PathBuf::from(workspace.worktree_path.unwrap());
    let branch = workspace.branch.unwrap();
    assert!(wt.join(".git").exists(), "{wt:?}");
    // The lane ends: its sweep removes the worktree (the branch stays).
    git_in(
        &repo,
        &["worktree", "remove", "--force", wt.to_str().unwrap()],
    );
    assert!(!wt.exists());
    b.fake.set_script(manual_script());

    let answered = unwrap_ok(
        a.host
            .mcp()
            .thread_resend(
                &coord,
                resend_args(&tid, Some("peer-b"), "resend", "rs-wt-1"),
            )
            .await,
    );
    assert_eq!(answered["host"], "peer-b", "{answered}");
    assert_eq!(answered["choice"], "resend", "{answered}");
    let caller = wait_for_active_caller(&b.host, &b.fake, &tid).await;
    assert!(!caller.run_id.as_str().is_empty());
    assert!(wt.join(".git").exists(), "the worktree is back at {wt:?}");
    assert_eq!(git_in(&wt, &["branch", "--show-current"]), branch);
    assert!(
        b.fake
            .start_cwds()
            .iter()
            .any(|(t, cwd, _)| t == &tid && std::path::Path::new(cwd) == wt),
        "the engine started in the restored worktree"
    );
    let notices: Vec<String> = b
        .host
        .store()
        .read_after(&tid, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::UserNotified(n) => Some(n.text),
            _ => None,
        })
        .collect();
    assert_eq!(
        notices,
        vec![format!(
            "Recreated the worktree from branch {branch}. Changes that were never committed are not in it."
        )]
    );
    assert!(open_hold(&b.host, &tid).is_none());
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// Drop with host clears the Retry or drop and sends nothing; the same clientRequestId answers
/// the recorded result once more without applying it again, and names the same action only. A
/// resend whose engine fails again opens a new Retry or drop, which a retry of that key leaves
/// alone.
#[tokio::test]
async fn resend_and_drop_with_host_apply_once_per_key() {
    let (a, b) = linked_pair().await;
    let (_, coord) = create_active_thread(
        &a.host,
        &a.fake,
        "rs-key-coord",
        "Coordinator",
        RuntimeMode::Auto,
    )
    .await;
    let tid = remote_failed_start(&a, &b, &coord, "rs-key-launch").await;
    assert_eq!(runs_started(&b.host, &tid), 1);

    // Resend while the engine still cannot start: one more start, one new Retry or drop.
    let first = open_hold(&b.host, &tid).unwrap();
    unwrap_ok(
        a.host
            .mcp()
            .thread_resend(
                &coord,
                resend_args(&tid, Some("peer-b"), "resend", "rs-key-1"),
            )
            .await,
    );
    until("the resent start fails again", || {
        runs_started(&b.host, &tid) == 2
            && open_hold(&b.host, &tid).is_some_and(|h| h.request_id != first.request_id)
    })
    .await;
    let again = unwrap_ok(
        a.host
            .mcp()
            .thread_resend(
                &coord,
                resend_args(&tid, Some("peer-b"), "resend", "rs-key-1"),
            )
            .await,
    );
    assert_eq!(again["deduplicated"], true, "{again}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        runs_started(&b.host, &tid),
        2,
        "a retry never resends twice"
    );
    assert!(
        open_hold(&b.host, &tid).is_some(),
        "the new Retry or drop stays"
    );

    // Drop: the hold closes, its messages are discarded, nothing starts.
    let starts = b.fake.start_cwds().len();
    let dropped = unwrap_ok(
        a.host
            .mcp()
            .thread_resend(
                &coord,
                resend_args(&tid, Some("peer-b"), "drop", "rs-key-2"),
            )
            .await,
    );
    assert_eq!(dropped["choice"], "drop", "{dropped}");
    assert!(open_hold(&b.host, &tid).is_none(), "the prompt is cleared");
    let fold = b.host.store().fold(&tid).unwrap();
    assert!(fold.held_inputs.is_empty(), "{:?}", fold.held_inputs);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(runs_started(&b.host, &tid), 2, "nothing was sent");
    assert_eq!(b.fake.start_cwds().len(), starts, "no engine start");
    let replay = unwrap_ok(
        a.host
            .mcp()
            .thread_resend(
                &coord,
                resend_args(&tid, Some("peer-b"), "drop", "rs-key-2"),
            )
            .await,
    );
    assert_eq!(replay["deduplicated"], true, "{replay}");
    let mismatch = surface_error(
        a.host
            .mcp()
            .thread_resend(
                &coord,
                resend_args(&tid, Some("peer-b"), "resend", "rs-key-2"),
            )
            .await,
    );
    assert_eq!(mismatch.reason, "idempotency_mismatch", "{mismatch:?}");
    // Nothing pending any more: a new key says so and changes nothing.
    let none = surface_error(
        a.host
            .mcp()
            .thread_resend(
                &coord,
                resend_args(&tid, Some("peer-b"), "resend", "rs-key-3"),
            )
            .await,
    );
    assert_eq!(none.reason, "no_pending_resend", "{none:?}");
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// The rules of a remote thread.send apply: a caller below the thread's runtime mode is refused,
/// and a worker member of the mesh reaches only the threads it launched there. A refused answer
/// leaves the Retry or drop open.
#[tokio::test]
async fn resend_with_host_keeps_the_runtime_mode_and_worker_rules() {
    let (a, b) = linked_pair().await;
    let (_, coord) = create_active_thread(
        &a.host,
        &a.fake,
        "rs-rule-coord",
        "Coordinator",
        RuntimeMode::Auto,
    )
    .await;
    let (_, restricted) = create_active_thread(
        &a.host,
        &a.fake,
        "rs-rule-other",
        "Restricted",
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let (_, full) = create_active_thread(
        &a.host,
        &a.fake,
        "rs-rule-full",
        "Other",
        RuntimeMode::FullAccess,
    )
    .await;
    let tid = remote_failed_start(&a, &b, &coord, "rs-rule-launch").await;
    let above = surface_error(
        a.host
            .mcp()
            .thread_resend(
                &restricted,
                resend_args(&tid, Some("peer-b"), "drop", "rs-rule-1"),
            )
            .await,
    );
    assert_eq!(above.reason, "runtime_mode_escalation_denied", "{above:?}");
    assert!(
        open_hold(&b.host, &tid).is_some(),
        "nothing refused was applied"
    );
    b.access.set_member_role("peer-a", PeerRole::Worker);
    let denied = surface_error(
        a.host
            .mcp()
            .thread_resend(
                &full,
                resend_args(&tid, Some("peer-b"), "drop", "rs-rule-2"),
            )
            .await,
    );
    assert_eq!(denied.reason, "not_authorized", "{denied:?}");
    assert!(
        open_hold(&b.host, &tid).is_some(),
        "nothing refused was applied"
    );
    // The launcher still may.
    unwrap_ok(
        a.host
            .mcp()
            .thread_resend(
                &coord,
                resend_args(&tid, Some("peer-b"), "drop", "rs-rule-3"),
            )
            .await,
    );
    assert!(open_hold(&b.host, &tid).is_none());
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// A machine before remote_dispatch.resend/1 is told to update and is sent nothing (it would
/// refuse the op as a bad frame).
#[tokio::test]
async fn resend_on_an_older_peer_is_refused_before_sending() {
    use futures_util::{SinkExt, StreamExt};
    use goat2_contracts::{HostFrame, MeshHello};
    use goat2_host::ws::peer::{
        MESH_CAP_REMOTE_DISPATCH, MESH_CAP_REMOTE_ORGANIZE, MESH_CAP_REMOTE_SEND_MODE,
        MESH_CAP_REMOTE_STOP,
    };
    use tokio_tungstenite::tungstenite::Message;
    struct OlderPeer(Arc<std::sync::atomic::AtomicUsize>);
    #[async_trait]
    impl PeerDialer for OlderPeer {
        async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            let (client, server) = tokio::io::duplex(1 << 16);
            let frames = self.0.clone();
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let hello = HostFrame::MeshHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec![
                            MESH_CAP_REMOTE_DISPATCH.into(),
                            MESH_CAP_REMOTE_SEND_MODE.into(),
                            MESH_CAP_REMOTE_STOP.into(),
                            MESH_CAP_REMOTE_ORGANIZE.into(),
                        ],
                        host_version: "test".into(),
                    },
                    machine: serde_json::from_value(
                        serde_json::json!({"nodeId":"peer-b", "name":"peer-b"}),
                    )
                    .unwrap(),
                };
                ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                    .await
                    .unwrap();
                while let Some(Ok(message)) = ws.next().await {
                    if matches!(message, Message::Text(_)) {
                        frames.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            });
            Ok(OpenedPeerStream {
                stream: peer_io(Vec::new(), client),
                peer_node_id: "peer-b".into(),
                peer_name: "peer-b".into(),
                expect_device: Some("peer-b".into()),
            })
        }
    }
    let frames = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    a.host.set_peer_dialer(Arc::new(OlderPeer(frames.clone())));
    let (_, coord) = create_active_thread(
        &a.host,
        &a.fake,
        "rs-old-coord",
        "Coordinator",
        RuntimeMode::Auto,
    )
    .await;
    let refused = surface_error(
        a.host
            .mcp()
            .thread_resend(
                &coord,
                resend_args(
                    &ThreadId::from("thr_remote"),
                    Some("peer-b"),
                    "resend",
                    "rs-old-1",
                ),
            )
            .await,
    );
    assert_eq!(refused.reason, "remote_outdated", "{refused:?}");
    assert!(
        refused.message.contains("Update GOAT 2 on peer-b"),
        "{}",
        refused.message
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        frames.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "nothing was sent to the older peer"
    );
    a.host.shutdown().await;
}

/// Archiving a thread with thread.organize and host drops its open Retry or drop: an archived
/// thread asks nobody to resend.
#[tokio::test]
async fn archive_with_host_drops_the_open_retry_or_drop() {
    let (a, b) = linked_pair().await;
    let (_, coord) = create_active_thread(
        &a.host,
        &a.fake,
        "rs-arch-coord",
        "Coordinator",
        RuntimeMode::Auto,
    )
    .await;
    let tid = remote_failed_start(&a, &b, &coord, "rs-arch-launch").await;
    unwrap_ok(
        a.host
            .mcp()
            .thread_organize(
                &coord,
                organize(serde_json::json!({
                    "action": "archive", "threadId": tid, "host": "peer-b",
                    "clientRequestId": "rs-arch-1",
                })),
            )
            .await,
    );
    let card = b.host.store().card(&tid).unwrap();
    assert!(card.archived_at.is_some());
    assert!(open_hold(&b.host, &tid).is_none(), "the prompt is settled");
    assert_eq!(card.open_resends.unwrap_or(0), 0, "{card:?}");
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// On one machine: a coordinator answers the Retry or drop of a thread it launched there
/// (thread.resend without host), and may archive that launched thread (it is not its child;
/// thread.organize answered not_your_child before), which drops a pending Retry or drop.
#[tokio::test]
async fn a_local_coordinator_resends_and_archives_the_thread_it_launched() {
    let a = make_peer("peer-a", &["peer-a"], manual_script()).await;
    let (_, coord) = create_active_thread(
        &a.host,
        &a.fake,
        "rs-local-coord",
        "Coordinator",
        RuntimeMode::Auto,
    )
    .await;
    let launch = |key: &str| ThreadLaunchArgs {
        capabilities: None,
        title: format!("Local {key}"),
        host: None,
        project_id: None,
        cwd: Some("/tmp".into()),
        scratch: Some(true),
        generate_title: None,
        model_selection: None,
        runtime_mode: None,
        interaction_mode: None,
        workspace_strategy: None,
        message: Some("Work".into()),
        notify_on_completion: Some(false),
        linked: None,
        report_delivery: None,
        client_request_id: Some(key.into()),
        bot_work_kind: None,
        attachments: None,
        parent_thread_id: None,
        job_id: None,
        job_key: None,
        session_key: None,
        job_title: None,
        agent: None,
    };
    a.fake.set_script(failing());
    let first = unwrap_ok(
        a.host
            .mcp()
            .thread_launch(&coord, launch("rs-local-1"))
            .await,
    );
    let first = ThreadId::new(first["threadId"].as_str().unwrap().to_owned());
    until("Retry or drop opens", || {
        open_hold(&a.host, &first).is_some()
    })
    .await;
    a.fake.set_script(manual_script());
    unwrap_ok(
        a.host
            .mcp()
            .thread_resend(&coord, resend_args(&first, None, "resend", "rs-local-r1"))
            .await,
    );
    wait_for_active_caller(&a.host, &a.fake, &first).await;
    assert!(open_hold(&a.host, &first).is_none());
    // The calling thread cannot answer its own Retry or drop.
    let own = surface_error(
        a.host
            .mcp()
            .thread_resend(
                &coord,
                resend_args(&coord.thread_id, None, "drop", "rs-local-own"),
            )
            .await,
    );
    assert_eq!(own.reason, "not_allowed", "{own:?}");

    a.fake.set_script(failing());
    let second = unwrap_ok(
        a.host
            .mcp()
            .thread_launch(&coord, launch("rs-local-2"))
            .await,
    );
    let second = ThreadId::new(second["threadId"].as_str().unwrap().to_owned());
    until("Retry or drop opens", || {
        open_hold(&a.host, &second).is_some()
    })
    .await;
    assert!(
        a.host.store().card(&second).unwrap().parent.is_none(),
        "a launched thread is not a child"
    );
    unwrap_ok(
        a.host
            .mcp()
            .thread_organize(
                &coord,
                organize(serde_json::json!({
                    "action": "archive", "threadId": second, "clientRequestId": "rs-local-a1",
                })),
            )
            .await,
    );
    assert!(a.host.store().card(&second).unwrap().archived_at.is_some());
    assert!(
        open_hold(&a.host, &second).is_none(),
        "archiving settled the prompt"
    );
    a.host.shutdown().await;
}
