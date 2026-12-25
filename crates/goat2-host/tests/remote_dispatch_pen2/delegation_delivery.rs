//! Lane goat2_p1_delegation_delivery (docs/prd/catchup/P1.md rows P1-01.2, P1-01.4, P1-01.6):
//! delegated results and completion notices reach the thread that started the work.

use super::*;

use goat2_host::api::{ReportOutcome, ReportResultArgs};

pub(super) fn connect(peer_a: &PeerNodeHarness, peer_b: &PeerNodeHarness) {
    let dialer_a = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer_a.register("peer-b", "peer-b", peer_b.streams.clone());
    peer_a.host.set_peer_dialer(dialer_a);
    let dialer_b = LoopbackMeshDialer::new("peer-b", "peer-b");
    dialer_b.register("peer-a", "peer-a", peer_a.streams.clone());
    peer_b.host.set_peer_dialer(dialer_b);
}

pub(super) fn remote_task(task: &str, key: &str) -> TaskCreateArgs {
    TaskCreateArgs {
        capabilities: None,
        interaction_mode: None,
        task: task.into(),
        title: Some("Remote reporting task".into()),
        cwd: Some("/tmp".into()),
        host: None,
        model: None,
        target: Some(TaskCreateTarget {
            driver: None,
            host: Some("peer-b".into()),
            provider_instance_id: None,
            model: None,
            options: None,
        }),
        runtime_mode: None,
        role: None,
        continue_from: None,
        isolation: None,
        workspace_strategy: None,
        mode: None,
        timeout_ms: None,
        client_request_id: Some(key.into()),
        machine: None,
        bot_work_kind: None,
        attachments: None,
    }
}

/// P1-01.2 (GOAT 1 #3178): a task delegated to another machine records its structured result
/// with `thread.report_result` ("The parent receives it when this run ends"), and the origin's
/// completion wake carries that result: its outcome and summary, the way a local child's
/// `child.reported` does (actor `after_run`). GOAT 1 settles a remote run from the worker's
/// own report (`apps/server/src/remoteReports/RemoteReportService.ts:767-800` @ 916b5ccc1).
#[tokio::test]
async fn remote_task_report_result_reaches_the_origin_with_its_outcome() {
    let peer_a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let peer_b = make_peer("peer-b", &["peer-a", "peer-b"], manual_script()).await;
    connect(&peer_a, &peer_b);
    let (coord_id, coord_caller) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "coord-report-result",
        "Origin Coord",
        RuntimeMode::Auto,
    )
    .await;

    let task = unwrap_ok(
        peer_a
            .host
            .mcp()
            .task_create(
                &coord_caller,
                remote_task("Fix the build", "remote-report-result"),
            )
            .await,
    );
    let task_tid = ThreadId::new(task["threadId"].as_str().unwrap().to_owned());
    let worker = wait_for_active_caller(&peer_b.host, &peer_b.fake, &task_tid).await;
    assert_eq!(worker.kind, ThreadKind::Worker);

    let recorded = unwrap_ok(
        peer_b
            .host
            .mcp()
            .report_result(
                &worker,
                ReportResultArgs {
                    outcome: ReportOutcome::Blocked,
                    summary: "Staging credentials are missing".into(),
                    branch: Some("fix/build".into()),
                    commits: None,
                    pull_requests: None,
                    tests: None,
                    run_id: Some(worker.run_id.clone()),
                },
            )
            .await,
    );
    assert_eq!(recorded["recorded"], true);

    peer_b.fake.finish_turn(&task_tid, "Wrapping up now.");
    let wake = wait_for_log_matching(&peer_a.host, &coord_id, "remote completion wake", |t| {
        t.contains("(observed by GOAT)")
    })
    .await;
    assert!(
        wake.contains("Staging credentials are missing") && wake.contains("Branch: fix/build"),
        "the origin must receive the worker's reported result, got: {wake}"
    );
    assert!(
        wake.contains("]: failed (observed by GOAT)"),
        "a blocked report must not reach the origin as completed, got: {wake}"
    );

    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}

/// P1-01.4 / P1-01.6 (GOAT 1 #3392, #3490): a thread launched on this machine with
/// `notifyOnCompletion` is running when the server stops. On the next start its run settles as
/// interrupted, and the launcher is told, the same as a remote origin is (the remote watcher
/// resumes from its persisted `completion_seq`) and as a parent is told of a child
/// (`settle.rs` "a worker that was running wakes its parent").
#[tokio::test]
async fn local_launch_run_ended_by_a_restart_still_wakes_the_launcher() {
    local_launch_restart_case(false).await;
}

/// Review of slice 1: a launch saved by a host from before `completionSeq` (no position) is
/// still reported when the restart that upgrades the host settles its run.
#[tokio::test]
async fn a_launch_saved_without_a_completion_position_still_wakes_the_launcher() {
    local_launch_restart_case(true).await;
}

async fn local_launch_restart_case(strip_completion_seq: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let open = |generation: u64, fake: FakeEngine| {
        let mut opts = HostOptions::new(path.clone(), generation, "ui-token".into(), "/tmp".into())
            .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
            .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch));
        opts.memory_sample = Duration::from_secs(3600);
        opts.child_coalesce = Duration::from_millis(10);
        opts.collect_window = Duration::from_millis(10);
        let (store, report) = LaneAStore::open(&path).unwrap();
        let settled: Vec<ThreadId> = report
            .settled
            .iter()
            .map(|s| ThreadId::new(s.thread_id.clone()))
            .collect();
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(fake),
            StallRecorder::open(&path).unwrap(),
        )
        .unwrap();
        (host, settled)
    };

    let fake = FakeEngine::new(manual_script());
    let (host, settled) = open(1, fake.clone());
    host.start(&settled).await.unwrap();
    let (coord_id, coord_caller) = create_active_thread(
        &host,
        &fake,
        "coord-restart",
        "Coordinator",
        RuntimeMode::Auto,
    )
    .await;
    let launched = unwrap_ok(
        host.mcp()
            .thread_launch(
                &coord_caller,
                ThreadLaunchArgs {
                    capabilities: None,
                    interaction_mode: None,
                    title: "Lane cut by a restart".into(),
                    host: None,
                    project_id: None,
                    cwd: Some("/tmp".into()),
                    scratch: Some(true),
                    generate_title: None,
                    model_selection: None,
                    runtime_mode: None,
                    workspace_strategy: None,
                    message: Some("Long work".into()),
                    notify_on_completion: Some(true),
                    linked: None,
                    report_delivery: None,
                    client_request_id: Some("launch-before-restart".into()),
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
    let lane_id = ThreadId::new(launched["threadId"].as_str().unwrap().to_owned());
    wait_for_active_caller(&host, &fake, &lane_id).await;
    // The coordinator's own run ends so its wake can start a run after the restart.
    fake.finish_turn(&coord_id, "launched");
    host.shutdown().await;
    drop(host);
    if strip_completion_seq {
        let state_path = path.join("remote-dispatch").join("state.json");
        let mut state: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
        let launch = state["localLaunches"][lane_id.as_str()]
            .as_object_mut()
            .expect("the launch is saved");
        assert!(launch.remove("completionSeq").is_some());
        std::fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();
    }

    let fake = FakeEngine::new(manual_script());
    let (host, settled) = open(2, fake.clone());
    assert!(
        settled.contains(&lane_id),
        "the store settles the launched thread's run on open"
    );
    host.start(&settled).await.unwrap();
    let wake = wait_for_log_matching(&host, &coord_id, "completion wake after restart", |t| {
        t.contains("(observed by GOAT)") && t.contains(lane_id.as_str())
    })
    .await;
    assert!(wake.contains("<remote_reports>"));
    host.shutdown().await;
}

/// One peer opened on `path` (an earlier peer's data folder when it restarts).
pub(super) async fn make_peer_at(
    node_id: &str,
    members: &[&str],
    path: &std::path::Path,
    generation: u64,
) -> (PeerNodeHarness, Vec<ThreadId>) {
    make_tuned_peer_at(node_id, members, path, generation, |_| {}).await
}

/// [make_peer_at] with bots.
pub(super) async fn make_bot_peer_at(
    node_id: &str,
    members: &[&str],
    path: &std::path::Path,
    generation: u64,
) -> (PeerNodeHarness, Vec<ThreadId>) {
    let bots = |opts: &mut HostOptions| {
        opts.bot_runtime = Some(goat2_host::bot::runtime::BotService::FACTORY);
    };
    make_tuned_peer_at(node_id, members, path, generation, bots).await
}

async fn make_tuned_peer_at(
    node_id: &str,
    members: &[&str],
    path: &std::path::Path,
    generation: u64,
    tune: impl FnOnce(&mut HostOptions),
) -> (PeerNodeHarness, Vec<ThreadId>) {
    let mut opts = HostOptions::new(
        path.to_path_buf(),
        generation,
        "ui-token".into(),
        "/tmp".into(),
    )
    .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
    .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch));
    opts.memory_sample = Duration::from_secs(3600);
    opts.child_coalesce = Duration::from_millis(10);
    opts.collect_window = Duration::from_millis(10);
    tune(&mut opts);
    // A restarted peer's aborted router task lets go of the old store a moment later.
    let start = Instant::now();
    let (store, report) = loop {
        match LaneAStore::open(path) {
            Ok(opened) => break opened,
            Err(error) if start.elapsed() < Duration::from_secs(10) => {
                let _ = error;
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(error) => panic!("store of {node_id} stays locked: {error:?}"),
        }
    };
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let fake = FakeEngine::new(manual_script());
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    let machine: MachineRef =
        serde_json::from_value(serde_json::json!({"nodeId": node_id, "name": node_id})).unwrap();
    host.set_machine(machine);
    let access = PeerAccess::new(node_id);
    access.set_members(
        members
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<BTreeSet<_>>(),
    );
    let (streams, rx) = mpsc::channel(32);
    let router = peer_router(Arc::new(host.clone()), access.clone(), WsOptions::default());
    let server = tokio::spawn(serve_peers(rx, router));
    let harness = PeerNodeHarness {
        _dir: tempfile::tempdir().unwrap(),
        host,
        fake,
        access,
        streams,
        server,
    };
    (harness, settled)
}

/// Review of slice 1: a run end replayed after a restart reports that run's own result, even
/// when a later run of the same worker already recorded another report.
#[tokio::test]
async fn a_replayed_remote_run_end_carries_that_runs_own_report() {
    let b_dir = tempfile::tempdir().unwrap();
    let peer_a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let (peer_b, settled) = make_peer_at("peer-b", &["peer-a", "peer-b"], b_dir.path(), 1).await;
    peer_b.host.start(&settled).await.unwrap();
    let dialer_a = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer_a.register("peer-b", "peer-b", peer_b.streams.clone());
    peer_a.host.set_peer_dialer(dialer_a.clone());
    // The origin stays a bound member but cannot be reached from peer-b: run ends wait for it.
    let unreachable = LoopbackMeshDialer::new("peer-b", "peer-b");
    let (closed, _) = mpsc::channel(1);
    unreachable.register("peer-a", "peer-a", closed);
    peer_b.host.set_peer_dialer(unreachable);
    let (coord_id, coord_caller) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "coord-replay",
        "Origin Coord",
        RuntimeMode::Auto,
    )
    .await;
    let task = unwrap_ok(
        peer_a
            .host
            .mcp()
            .task_create(&coord_caller, remote_task("Two rounds", "remote-replay"))
            .await,
    );
    let task_tid = ThreadId::new(task["threadId"].as_str().unwrap().to_owned());
    let report = |outcome, summary: &str, run_id: RunId| ReportResultArgs {
        outcome,
        summary: summary.into(),
        branch: None,
        commits: None,
        pull_requests: None,
        tests: None,
        run_id: Some(run_id),
    };
    let first = wait_for_active_caller(&peer_b.host, &peer_b.fake, &task_tid).await;
    unwrap_ok(
        peer_b
            .host
            .mcp()
            .report_result(
                &first,
                report(
                    ReportOutcome::Blocked,
                    "first round is blocked",
                    first.run_id.clone(),
                ),
            )
            .await,
    );
    peer_b.fake.finish_turn(&task_tid, "first answer");
    unwrap_ok(
        peer_a
            .host
            .mcp()
            .thread_send(
                &coord_caller,
                ThreadSendArgs {
                    thread_id: task_tid.clone(),
                    host: Some("peer-b".into()),
                    text: "Second round".into(),
                    mode: Some(InputMode::Followup),
                    client_request_id: Some("second-round".into()),
                    wait_for_reply: None,
                    wait_timeout_ms: None,
                    reply_to: None,
                    attachments: None,
                    purpose: None,
                    subject: None,
                },
            )
            .await,
    );
    let start = Instant::now();
    let second = loop {
        let caller = wait_for_active_caller(&peer_b.host, &peer_b.fake, &task_tid).await;
        if caller.run_id != first.run_id {
            break caller;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "second run starts"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    unwrap_ok(
        peer_b
            .host
            .mcp()
            .report_result(
                &second,
                report(
                    ReportOutcome::Succeeded,
                    "second round done",
                    second.run_id.clone(),
                ),
            )
            .await,
    );
    peer_b.fake.finish_turn(&task_tid, "second answer");
    // Wait until both run ends are in peer-b's log, then restart peer-b with the origin reachable.
    let start = Instant::now();
    while peer_b
        .host
        .store()
        .read_after(&task_tid, 0)
        .unwrap()
        .iter()
        .filter(|l| matches!(l.event, LogEvent::RunFinished(_)))
        .count()
        < 2
    {
        assert!(start.elapsed() < Duration::from_secs(10), "both runs end");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    peer_b.host.shutdown().await;
    peer_b.server.abort();
    drop(peer_b);
    let (peer_b, settled) = make_peer_at("peer-b", &["peer-a", "peer-b"], b_dir.path(), 2).await;
    dialer_a.register("peer-b", "peer-b", peer_b.streams.clone());
    let dialer_b = LoopbackMeshDialer::new("peer-b", "peer-b");
    dialer_b.register("peer-a", "peer-a", peer_a.streams.clone());
    peer_b.host.set_peer_dialer(dialer_b);
    peer_b.host.start(&settled).await.unwrap();

    let first_wake = wait_for_log_matching(&peer_a.host, &coord_id, "first run end", |t| {
        t.contains("(observed by GOAT)") && t.contains("first round is blocked")
    })
    .await;
    assert!(
        first_wake.contains("]: failed (observed by GOAT)"),
        "{first_wake}"
    );
    assert!(
        first_wake.contains("> blocked: first round is blocked"),
        "{first_wake}"
    );
    let second_wake = wait_for_log_matching(&peer_a.host, &coord_id, "second run end", |t| {
        t.contains("(observed by GOAT)") && t.contains("second round done")
    })
    .await;
    assert!(
        second_wake.contains("]: completed (observed by GOAT)"),
        "{second_wake}"
    );

    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}

/// P1-01.8 item #3599 (and P0-03.3 orphaned children): a delegated task whose first message
/// the child could not take left a child its parent counted as running forever (the child was
/// made, `child.started` written, then its first input refused, `core/mcp_ops.rs` thread_start).
/// A first message too large for the log is refused before any child exists.
#[tokio::test]
async fn a_task_whose_first_message_cannot_be_taken_leaves_no_child() {
    let peer = make_peer("peer-a", &["peer-a"], manual_script()).await;
    let (coord_id, coord_caller) = create_active_thread(
        &peer.host,
        &peer.fake,
        "coord-big-task",
        "Parent",
        RuntimeMode::Auto,
    )
    .await;
    // Under the 64 KB task limit; twice that once JSON escapes it in the log line.
    let task = "\"".repeat(40_000);
    let mut args = remote_task(&task, "big-first-message");
    args.target = None;
    let error = match peer.host.mcp().task_create(&coord_caller, args).await {
        SurfaceResult::Error { error } => error,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert_eq!(error.reason, "payload_too_large", "{error:?}");
    let parent_log = peer.host.store().read_after(&coord_id, 0).unwrap();
    assert!(
        !parent_log
            .iter()
            .any(|l| matches!(l.event, LogEvent::ChildStarted(_))),
        "no child.started for a child that never got its task"
    );
    assert!(
        peer.host
            .store()
            .fold(&coord_id)
            .unwrap()
            .running_child_ids
            .is_empty()
    );
    assert!(
        !peer
            .host
            .store()
            .cards()
            .iter()
            .any(|c| c.kind == ThreadKind::Worker),
        "no child thread was made"
    );
    peer.host.shutdown().await;
}

/// Review of slice 4: a long `clientRequestId` (it names the child in `child.started`) counts
/// toward the log line too, so a task near the limit is still refused before anything is made.
#[tokio::test]
async fn a_long_key_counts_toward_the_task_log_line() {
    let peer = make_peer("peer-a", &["peer-a"], manual_script()).await;
    let (coord_id, coord_caller) = create_active_thread(
        &peer.host,
        &peer.fake,
        "coord-long-key",
        "Parent",
        RuntimeMode::Auto,
    )
    .await;
    let mut args = goat2_host::api::thread_start_input(
        "a".repeat(goat2_contracts::limits::BLOB_THRESHOLD_BYTES - 1024 - 64),
    );
    // 256 control characters: 1536 bytes once JSON escapes them.
    args.client_request_id = Some("\u{1}".repeat(256));
    let result = peer.host.mcp().thread_start(&coord_caller, args).await;
    match result {
        SurfaceResult::Error { error } => {
            assert_eq!(error.reason, "payload_too_large", "{error:?}")
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(
        !peer
            .host
            .store()
            .cards()
            .iter()
            .any(|c| c.kind == ThreadKind::Worker),
        "no child thread was made"
    );
    assert!(
        peer.host
            .store()
            .fold(&coord_id)
            .unwrap()
            .running_child_ids
            .is_empty()
    );
    peer.host.shutdown().await;
}

/// Review P2 of slice 2: a remote binding saved before `completionSeq` existed still reports the
/// run end the upgrading restart settled.
#[tokio::test]
async fn a_remote_binding_saved_without_a_completion_position_still_wakes_the_origin() {
    let b_dir = tempfile::tempdir().unwrap();
    let peer_a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let (peer_b, settled) = make_peer_at("peer-b", &["peer-a", "peer-b"], b_dir.path(), 1).await;
    peer_b.host.start(&settled).await.unwrap();
    let dialer_a = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer_a.register("peer-b", "peer-b", peer_b.streams.clone());
    peer_a.host.set_peer_dialer(dialer_a.clone());
    let dialer_b = LoopbackMeshDialer::new("peer-b", "peer-b");
    dialer_b.register("peer-a", "peer-a", peer_a.streams.clone());
    peer_b.host.set_peer_dialer(dialer_b);
    let (coord_id, coord_caller) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "coord-legacy-remote",
        "Origin Coord",
        RuntimeMode::Auto,
    )
    .await;
    let task = unwrap_ok(
        peer_a
            .host
            .mcp()
            .task_create(
                &coord_caller,
                remote_task("Long remote work", "legacy-remote"),
            )
            .await,
    );
    let task_tid = ThreadId::new(task["threadId"].as_str().unwrap().to_owned());
    wait_for_active_caller(&peer_b.host, &peer_b.fake, &task_tid).await;
    peer_b.host.shutdown().await;
    peer_b.server.abort();
    drop(peer_b);
    let state_path = b_dir.path().join("remote-dispatch").join("state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    let binding = state["originBindings"][task_tid.as_str()]
        .as_object_mut()
        .expect("the binding is saved");
    assert!(binding.remove("completionSeq").is_some());
    std::fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();

    let (peer_b, settled) = make_peer_at("peer-b", &["peer-a", "peer-b"], b_dir.path(), 2).await;
    assert!(settled.contains(&task_tid));
    dialer_a.register("peer-b", "peer-b", peer_b.streams.clone());
    let dialer_b = LoopbackMeshDialer::new("peer-b", "peer-b");
    dialer_b.register("peer-a", "peer-a", peer_a.streams.clone());
    peer_b.host.set_peer_dialer(dialer_b);
    peer_b.host.start(&settled).await.unwrap();
    wait_for_log_matching(
        &peer_a.host,
        &coord_id,
        "run end settled by the restart",
        |t| t.contains("(observed by GOAT)") && t.contains(task_tid.as_str()),
    )
    .await;
    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}
