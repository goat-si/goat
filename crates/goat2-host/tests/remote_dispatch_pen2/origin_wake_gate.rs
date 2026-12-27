//! Lane OW (owner 2026-12-07): a launched thread wakes its launcher once, when its work is done:
//! a turn that ends while a child of its own still runs sends nothing, a run that delivered a
//! terminal origin.report sends nothing more, and failures and questions still wake at once. The
//! same on this machine (thread.launch) and from another one (Pen 2).

use super::delegation_delivery::{connect, remote_task};
use super::*;

use goat2_host::engine::TurnOutcome;

fn observed_wakes(host: &Host, tid: &ThreadId) -> Vec<String> {
    host.store()
        .read_after(tid, 0)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(input) if input.text.contains("(observed by GOAT)") => {
                Some(input.text)
            }
            _ => None,
        })
        .collect()
}

/// Waits for a turn of `tid` to be running on `fake` (a run started after a wake or a send).
async fn wait_turn(fake: &FakeEngine, tid: &ThreadId) {
    let start = Instant::now();
    while fake.active_turn(tid).is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for a turn on {tid}"
        );
        // discipline-allow: test-fixed-sleep bounded poll until the turn starts (10 s deadline above)
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Ends the running turn of `tid` and waits (bounded) until its host has settled that run. Input
/// that reaches the thread before then is steered into the turn that already ended: the fake
/// engine accepts every steer, so no new turn would start (a real engine refuses it and the host
/// queues the input). Under load that window is wide enough to fail a test.
async fn finish_and_settle(host: &Host, fake: &FakeEngine, tid: &ThreadId, answer: &str) {
    assert!(fake.finish_turn(tid, answer), "no turn running on {tid}");
    let start = Instant::now();
    while host
        .store()
        .card(tid)
        .is_some_and(|card| card.active_run_id.is_some())
    {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for the run of {tid} to settle"
        );
        // discipline-allow: test-fixed-sleep bounded poll until the run settles (10 s deadline above)
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn launch_args(host: Option<&str>, key: &str) -> ThreadLaunchArgs {
    ThreadLaunchArgs {
        capabilities: None,
        interaction_mode: None,
        title: "Loop lane".into(),
        host: host.map(str::to_owned),
        project_id: None,
        cwd: Some("/tmp".into()),
        scratch: Some(true),
        generate_title: None,
        model_selection: None,
        runtime_mode: None,
        workspace_strategy: None,
        message: Some("Run the loop".into()),
        notify_on_completion: Some(true),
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
    }
}

fn local_task(task: &str, key: &str) -> TaskCreateArgs {
    TaskCreateArgs {
        target: None,
        title: Some("Local worker".into()),
        ..remote_task(task, key)
    }
}

/// A coordinator on peer-a and a lane it launched on peer-a (`remote: false`) or peer-b.
struct Setup {
    peer_a: PeerNodeHarness,
    peer_b: PeerNodeHarness,
    coord_id: ThreadId,
    coord_caller: Caller,
    lane_id: ThreadId,
    lane_caller: Caller,
    remote: bool,
}

impl Setup {
    async fn new(remote: bool, key: &str) -> Self {
        Self::with(remote, key, |_| {}).await
    }

    /// A lane launched with `adjust` applied to its launch arguments, its first turn running.
    async fn with(remote: bool, key: &str, adjust: impl FnOnce(&mut ThreadLaunchArgs)) -> Self {
        let (peer_a, peer_b, coord_id, coord_caller, lane_id) =
            launch_lane(remote, key, adjust).await;
        let lane_peer = if remote { &peer_b } else { &peer_a };
        let lane_caller = wait_for_active_caller(&lane_peer.host, &lane_peer.fake, &lane_id).await;
        Self {
            peer_a,
            peer_b,
            coord_id,
            coord_caller,
            lane_id,
            lane_caller,
            remote,
        }
    }

    fn lane_peer(&self) -> &PeerNodeHarness {
        if self.remote {
            &self.peer_b
        } else {
            &self.peer_a
        }
    }

    async fn shutdown(self) {
        self.peer_a.host.shutdown().await;
        self.peer_b.host.shutdown().await;
    }
}

/// Two connected peers, a coordinator on peer-a, and the lane it launched on peer-a or peer-b.
async fn launch_lane(
    remote: bool,
    key: &str,
    adjust: impl FnOnce(&mut ThreadLaunchArgs),
) -> (PeerNodeHarness, PeerNodeHarness, ThreadId, Caller, ThreadId) {
    let peer_a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let peer_b = make_peer("peer-b", &["peer-a", "peer-b"], manual_script()).await;
    connect(&peer_a, &peer_b);
    let (coord_id, coord_caller) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        &format!("coord-{key}"),
        "Coordinator",
        RuntimeMode::FullAccess,
    )
    .await;
    let mut args = launch_args(remote.then_some("peer-b"), &format!("launch-{key}"));
    adjust(&mut args);
    let launched = unwrap_ok(peer_a.host.mcp().thread_launch(&coord_caller, args).await);
    let lane_id = ThreadId::new(launched["threadId"].as_str().unwrap().to_owned());
    (peer_a, peer_b, coord_id, coord_caller, lane_id)
}

/// A1: the lane ends a turn while its child runs (no wake), the child's result wakes the lane, and
/// the lane's last turn ends: exactly one wake, carrying that last answer.
async fn child_case(remote: bool) {
    let s = Setup::new(remote, if remote { "child-r" } else { "child-l" }).await;
    let lane = s.lane_peer();
    let child = unwrap_ok(
        lane.host
            .mcp()
            .task_create(&s.lane_caller, local_task("Check one thing", "child-1"))
            .await,
    );
    let child_id = ThreadId::new(child["childThreadId"].as_str().unwrap().to_owned());
    wait_turn(&lane.fake, &child_id).await;

    finish_and_settle(&lane.host, &lane.fake, &s.lane_id, "Waiting on my worker").await;
    assert!(lane.fake.finish_turn(&child_id, "Worker result"));
    wait_turn(&lane.fake, &s.lane_id).await;
    assert!(lane.fake.finish_turn(&s.lane_id, "Lane finished for real"));

    wait_for_log_matching(&s.peer_a.host, &s.coord_id, "final completion wake", |t| {
        t.contains("(observed by GOAT)") && t.contains("> Lane finished for real")
    })
    .await;
    // Wakes reach the launcher in run order, so an intermediate one would already be here.
    let wakes = observed_wakes(&s.peer_a.host, &s.coord_id);
    assert_eq!(wakes.len(), 1, "one completion wake, got {wakes:#?}");
    s.shutdown().await;
}

#[tokio::test]
async fn local_lane_with_a_running_child_wakes_its_launcher_once() {
    child_case(false).await;
}

#[tokio::test]
async fn remote_lane_with_a_running_child_wakes_its_origin_once() {
    child_case(true).await;
}

/// A2: a run that delivered origin.report(completed) sends no GOAT-observed wake when it ends; a
/// later run (a follow-up message) without a report wakes once.
async fn report_case(remote: bool) {
    let s = Setup::new(remote, if remote { "rpt-r" } else { "rpt-l" }).await;
    let lane = s.lane_peer();
    unwrap_ok(
        lane.host
            .mcp()
            .origin_report(
                &s.lane_caller,
                OriginReportArgs {
                    status: OriginReportStatus::Completed,
                    summary: "Lane landed abc123".into(),
                    client_request_id: Some("final-report".into()),
                    attachments: None,
                },
            )
            .await,
    );
    wait_for_log_matching(&s.peer_a.host, &s.coord_id, "terminal report", |t| {
        t.contains("> Lane landed abc123")
    })
    .await;
    finish_and_settle(
        &lane.host,
        &lane.fake,
        &s.lane_id,
        "Goodbye after reporting",
    )
    .await;

    unwrap_ok(
        s.peer_a
            .host
            .mcp()
            .thread_send(
                &s.coord_caller,
                ThreadSendArgs {
                    thread_id: s.lane_id.clone(),
                    host: s.remote.then(|| "peer-b".to_owned()),
                    text: "One more question".into(),
                    mode: None,
                    client_request_id: Some("follow-up".into()),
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
    wait_turn(&lane.fake, &s.lane_id).await;
    assert!(lane.fake.finish_turn(&s.lane_id, "Follow-up answered"));
    wait_for_log_matching(&s.peer_a.host, &s.coord_id, "follow-up wake", |t| {
        t.contains("(observed by GOAT)") && t.contains("> Follow-up answered")
    })
    .await;
    let wakes = observed_wakes(&s.peer_a.host, &s.coord_id);
    assert_eq!(
        wakes.len(),
        1,
        "the reported run sent a second wake: {wakes:#?}"
    );
    s.shutdown().await;
}

#[tokio::test]
async fn local_terminal_origin_report_is_its_runs_only_delivery() {
    report_case(false).await;
}

#[tokio::test]
async fn remote_terminal_origin_report_is_its_runs_only_delivery() {
    report_case(true).await;
}

/// A3: a failed turn wakes the launcher at once, even while a child still runs.
async fn failed_case(remote: bool) {
    let s = Setup::new(remote, if remote { "fail-r" } else { "fail-l" }).await;
    let lane = s.lane_peer();
    let child = unwrap_ok(
        lane.host
            .mcp()
            .task_create(&s.lane_caller, local_task("Long check", "child-f"))
            .await,
    );
    let child_id = ThreadId::new(child["childThreadId"].as_str().unwrap().to_owned());
    wait_turn(&lane.fake, &child_id).await;
    let turn_id = lane.fake.active_turn(&s.lane_id).unwrap();
    assert!(lane.fake.emit(
        &s.lane_id,
        EngineEvent::TurnFinished {
            turn_id,
            outcome: TurnOutcome::Failed {
                reason: "provider exploded".into(),
            },
        },
    ));
    let wake = wait_for_log_matching(&s.peer_a.host, &s.coord_id, "failure wake", |t| {
        t.contains("(observed by GOAT)") && t.contains("failed")
    })
    .await;
    assert!(wake.contains("provider exploded"), "{wake}");
    assert!(
        lane.fake.active_turn(&child_id).is_some(),
        "the child still runs"
    );
    s.shutdown().await;
}

#[tokio::test]
async fn local_failed_turn_wakes_at_once_with_a_running_child() {
    failed_case(false).await;
}

#[tokio::test]
async fn remote_failed_turn_wakes_at_once_with_a_running_child() {
    failed_case(true).await;
}

/// A4: a question the launched thread opens wakes the launcher at once (the remote path already
/// did; a thread launched on this machine now does too).
async fn question_case(remote: bool, opt: OptOut, key: &str) {
    let s = Setup::with(remote, key, |a| opt.apply(a)).await;
    let lane = s.lane_peer();
    assert!(lane.fake.emit(
        &s.lane_id,
        EngineEvent::RequestOpened {
            turn_id: lane.fake.active_turn(&s.lane_id).unwrap(),
            key: "question-key".into(),
            item_id: None,
            kind: RequestKind::Question,
            summary: "Which branch should I use?".into(),
            item: None,
        },
    ));
    let wake = wait_for_log_matching(&s.peer_a.host, &s.coord_id, "question wake", |t| {
        t.contains("Which branch should I use?") && t.contains("<remote_reports>")
    })
    .await;
    assert!(wake.contains("needs_input"), "{wake}");
    s.shutdown().await;
}

#[tokio::test]
async fn local_question_wakes_the_launcher_at_once() {
    question_case(false, OptOut::NONE, "ask-l").await;
}

#[tokio::test]
async fn remote_question_wakes_the_origin_at_once() {
    question_case(true, OptOut::NONE, "ask-r").await;
}

/// How a launch opts out of completion wakes (Defect C of #4182).
#[derive(Clone, Copy)]
struct OptOut {
    notify: Option<bool>,
    delivery: Option<ReportDeliveryMode>,
}

impl OptOut {
    const NONE: Self = Self {
        notify: None,
        delivery: None,
    };
    const NOTIFY_OFF: Self = Self {
        notify: Some(false),
        delivery: None,
    };
    const DELIVERY_NONE: Self = Self {
        notify: None,
        delivery: Some(ReportDeliveryMode::None),
    };

    fn apply(self, args: &mut ThreadLaunchArgs) {
        args.notify_on_completion = self.notify.or(args.notify_on_completion);
        args.report_delivery = self.delivery.or(args.report_delivery);
    }
}

/// Defect C: a launch that opted out of completion wakes is not woken when a run completes, but
/// a run that fails still wakes it at once. Wakes reach the launcher in run order, so a wake for
/// the completed first run would be in the log before the failure's.
async fn opted_out_failure_case(remote: bool, opt: OptOut, key: &str) {
    let s = Setup::with(remote, key, |a| opt.apply(a)).await;
    let lane = s.lane_peer();
    finish_and_settle(
        &lane.host,
        &lane.fake,
        &s.lane_id,
        "First turn done quietly",
    )
    .await;
    unwrap_ok(
        s.peer_a
            .host
            .mcp()
            .thread_send(
                &s.coord_caller,
                ThreadSendArgs {
                    thread_id: s.lane_id.clone(),
                    host: s.remote.then(|| "peer-b".to_owned()),
                    text: "Try the risky part".into(),
                    mode: None,
                    client_request_id: Some(format!("{key}-follow-up")),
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
    wait_turn(&lane.fake, &s.lane_id).await;
    let turn_id = lane.fake.active_turn(&s.lane_id).unwrap();
    assert!(lane.fake.emit(
        &s.lane_id,
        EngineEvent::TurnFinished {
            turn_id,
            outcome: TurnOutcome::Failed {
                reason: "provider exploded".into(),
            },
        },
    ));
    wait_for_log_matching(&s.peer_a.host, &s.coord_id, "failure wake", |t| {
        t.contains("(observed by GOAT)") && t.contains("provider exploded")
    })
    .await;
    let wakes = observed_wakes(&s.peer_a.host, &s.coord_id);
    assert_eq!(wakes.len(), 1, "only the failure wakes: {wakes:#?}");
    assert!(wakes[0].contains("failed"), "{}", wakes[0]);
    s.shutdown().await;
}

#[tokio::test]
async fn local_launch_without_completion_wakes_still_wakes_on_failure() {
    opted_out_failure_case(false, OptOut::NOTIFY_OFF, "oo-fail-l").await;
}

#[tokio::test]
async fn remote_launch_without_completion_wakes_still_wakes_on_failure() {
    opted_out_failure_case(true, OptOut::NOTIFY_OFF, "oo-fail-r").await;
}

#[tokio::test]
async fn local_launch_with_report_delivery_none_still_wakes_on_failure() {
    opted_out_failure_case(false, OptOut::DELIVERY_NONE, "dn-fail-l").await;
}

#[tokio::test]
async fn remote_launch_with_report_delivery_none_still_wakes_on_failure() {
    opted_out_failure_case(true, OptOut::DELIVERY_NONE, "dn-fail-r").await;
}

/// With `reportDelivery: "none"` the lane's own terminal `origin.report` never reaches the
/// launcher, so it does not settle its run: the run failing afterwards still wakes the launcher.
async fn undelivered_report_then_failure_case(remote: bool, key: &str) {
    let s = Setup::with(remote, key, |a| OptOut::DELIVERY_NONE.apply(a)).await;
    let lane = s.lane_peer();
    unwrap_ok(
        lane.host
            .mcp()
            .origin_report(
                &s.lane_caller,
                OriginReportArgs {
                    status: OriginReportStatus::Completed,
                    summary: "Nearly done".into(),
                    client_request_id: Some(format!("{key}-report")),
                    attachments: None,
                },
            )
            .await,
    );
    let turn_id = lane.fake.active_turn(&s.lane_id).unwrap();
    assert!(lane.fake.emit(
        &s.lane_id,
        EngineEvent::TurnFinished {
            turn_id,
            outcome: TurnOutcome::Failed {
                reason: "provider exploded".into(),
            },
        },
    ));
    wait_for_log_matching(&s.peer_a.host, &s.coord_id, "failure wake", |t| {
        t.contains("(observed by GOAT)") && t.contains("provider exploded")
    })
    .await;
    assert!(
        observed_wakes(&s.peer_a.host, &s.coord_id)
            .iter()
            .all(|wake| !wake.contains("Nearly done")),
        "the undelivered report reached the launcher"
    );
    s.shutdown().await;
}

#[tokio::test]
async fn local_undelivered_terminal_report_does_not_silence_a_failure() {
    undelivered_report_then_failure_case(false, "dn-rpt-l").await;
}

#[tokio::test]
async fn remote_undelivered_terminal_report_does_not_silence_a_failure() {
    undelivered_report_then_failure_case(true, "dn-rpt-r").await;
}

#[tokio::test]
async fn local_launch_without_completion_wakes_still_wakes_on_a_question() {
    question_case(false, OptOut::NOTIFY_OFF, "oo-ask-l").await;
}

#[tokio::test]
async fn remote_launch_without_completion_wakes_still_wakes_on_a_question() {
    question_case(true, OptOut::NOTIFY_OFF, "oo-ask-r").await;
}

#[tokio::test]
async fn remote_launch_with_report_delivery_none_still_wakes_on_a_question() {
    question_case(true, OptOut::DELIVERY_NONE, "dn-ask-r").await;
}

/// Defect C: a launch that opted out of completion wakes is still told that its lane's
/// workspace preparation failed (nothing reached the agent, so no run end follows).
async fn opted_out_preparation_case(remote: bool, key: &str) {
    // A repository with no commit yet: its HEAD cannot be the base of a worktree.
    let repo_dir = tempfile::tempdir().unwrap();
    let repo = repo_dir.path().to_path_buf();
    let status = std::process::Command::new("git")
        .current_dir(&repo)
        .args(["init", "-q", "-b", "main"])
        .status()
        .unwrap();
    assert!(status.success(), "git init");
    let (peer_a, peer_b, coord_id, _, lane_id) = launch_lane(remote, key, |a| {
        OptOut::NOTIFY_OFF.apply(a);
        a.scratch = None;
        a.cwd = Some(repo.to_string_lossy().into_owned());
        a.workspace_strategy = Some(goat2_contracts::WorkspaceStrategy::Worktree {
            base_ref: Some(serde_json::from_str("\"HEAD\"").unwrap()),
            branch: None,
            start_from_origin: None,
            submodules: None,
            repo_url: None,
            github_repo: None,
        });
    })
    .await;
    let wake = wait_for_log_matching(&peer_a.host, &coord_id, "preparation failure wake", |t| {
        t.contains(lane_id.as_str()) && t.contains("Workspace preparation failed")
    })
    .await;
    assert!(wake.contains("]: failed (observed by GOAT)"), "{wake}");
    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}

#[tokio::test]
async fn local_launch_without_completion_wakes_still_wakes_on_a_failed_preparation() {
    opted_out_preparation_case(false, "oo-prep-l").await;
}

#[tokio::test]
async fn remote_launch_without_completion_wakes_still_wakes_on_a_failed_preparation() {
    opted_out_preparation_case(true, "oo-prep-r").await;
}

/// A remote worker the lane dispatched counts as work in flight: the lane's turn that ends while
/// the worker runs sends nothing; its turn after the worker's result wakes the launcher once.
#[tokio::test]
async fn a_lane_waiting_on_its_remote_worker_wakes_its_launcher_once() {
    let s = Setup::new(false, "rworker").await;
    let task = unwrap_ok(
        s.peer_a
            .host
            .mcp()
            .task_create(&s.lane_caller, remote_task("Review on peer-b", "rworker-1"))
            .await,
    );
    let worker_id = ThreadId::new(task["threadId"].as_str().unwrap().to_owned());
    wait_turn(&s.peer_b.fake, &worker_id).await;

    finish_and_settle(
        &s.peer_a.host,
        &s.peer_a.fake,
        &s.lane_id,
        "Waiting on the reviewer",
    )
    .await;
    assert!(s.peer_b.fake.finish_turn(&worker_id, "Review: approve"));
    wait_turn(&s.peer_a.fake, &s.lane_id).await;
    assert!(
        s.peer_a
            .fake
            .finish_turn(&s.lane_id, "Lane merged after review")
    );
    wait_for_log_matching(&s.peer_a.host, &s.coord_id, "final completion wake", |t| {
        t.contains("(observed by GOAT)") && t.contains("> Lane merged after review")
    })
    .await;
    let wakes = observed_wakes(&s.peer_a.host, &s.coord_id);
    assert_eq!(wakes.len(), 1, "one completion wake, got {wakes:#?}");
    s.shutdown().await;
}

#[path = "message_reliability.rs"]
mod message_reliability;
