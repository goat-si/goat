//! Board actor wake (P0-01, P0-02, P0-06) on the fake engine: a routine child or launch result goes
//! to a board_only parent's board without waking the parent (live, through a launch, and in restart
//! recovery), an explicit legacy wake request still wakes, a board wake never releases a person's
//! Stop or usage-limit hold (live and after a restart), typed urgency and direct owner updates steer a normal
//! turn (any wake steers into a goal run, at once or at its next item or usage report), routine wakes
//! wait for a normal turn to end in one queued row per board, a parked board.wait wakes on a
//! matching post and after a restart, and an upgrade with many historical threads creates no board
//! and wakes nothing.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    BoardEvent, BoardEventKind, BoardId, BoardMemberId, BoardMembersInput, BoardMembershipOrigin,
    BoardPostInput, BoardReadInput, BoardTrustPartition, BoardWaitInput, BoardWaitResult,
    ChildResultStatus, ClientFrame, InputAccepted, InputMode, InputSource, LogEvent,
    ModelSelection, RequestKind, StartMode, ThreadId, ThreadKind,
};
use goat2_host::api::thread_start_input;
use goat2_host::api::{
    Caller, McpHost, SurfaceResult, ThreadLaunchArgs, ThreadStartMcpInput, WsHost,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::engine::{EngineEvent, TurnOutcome};
use goat2_host::mcp::circuit_breaker::{CircuitBreakerConfig, McpCircuitBreaker};
use goat2_host::pressure::{Sample, Sampler};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host_ports::board::{
    AuthenticatedPrincipal, BoardEffectiveWakePolicy as Wake, BoardService, BoardStore,
    FileBoardStore, NoAttachments, SystemClock,
};

const WAIT: Duration = Duration::from_secs(30);

#[derive(Debug)]
struct QuietMachine;

impl Sampler for QuietMachine {
    fn sample(&self) -> Sample {
        Sample {
            load_per_core: Some(0.2),
            memory_free_ratio: Some(0.5),
            ..Sample::default()
        }
    }
}

struct T {
    host: Host,
    log: Arc<LaneAStore>,
    fake: FakeEngine,
    _dir: Option<tempfile::TempDir>,
}

fn manual() -> FakeScript {
    FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }
}

fn opts(dir: &std::path::Path, generation: u64) -> HostOptions {
    HostOptions {
        collect_window: Duration::from_millis(150),
        child_coalesce: Duration::from_millis(150),
        memory_sample: Duration::from_secs(3600),
        max_wait: Duration::from_secs(5),
        pressure_sampler: Some(Arc::new(QuietMachine)),
        skills_home_dir: Some(dir.join("no-home")),
        ..HostOptions::new(
            dir.to_path_buf(),
            generation,
            "ui-token".into(),
            "/tmp".into(),
        )
    }
}

async fn open_at(path: &std::path::Path, dir: Option<tempfile::TempDir>, generation: u64) -> T {
    let (store, report) = LaneAStore::open(path).unwrap();
    let settled: Vec<ThreadId> = (report.settled.iter())
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let log = Arc::new(store);
    let fake = FakeEngine::new(manual());
    let stall = StallRecorder::open(path).unwrap();
    let host = Host::open(
        opts(path, generation),
        log.clone(),
        Arc::new(fake.clone()),
        stall,
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();
    T {
        host,
        log,
        fake,
        _dir: dir,
    }
}

async fn setup() -> T {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    open_at(&path, Some(dir), 1).await
}

/// Runs the first host generation on its own runtime and drops it (a crash), keeping the folder.
fn first_generation<R: Send + 'static>(
    path: std::path::PathBuf,
    f: impl FnOnce(T) -> std::pin::Pin<Box<dyn std::future::Future<Output = R> + Send>> + Send + 'static,
) -> R {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let out = rt.block_on(async move { f(open_at(&path, None, 1).await).await });
        drop(rt);
        out
    })
    .join()
    .unwrap()
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < WAIT, "timed out waiting for: {what}");
        // discipline-allow: test-fixed-sleep poll interval of a wait bounded by WAIT, never a fixed wait
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn events(t: &T, id: &ThreadId) -> Vec<LogEvent> {
    let lines = t.host.store().read_after(id, 0).unwrap();
    lines.into_iter().map(|l| l.event).collect()
}

fn accepted(t: &T, id: &ThreadId, prefix: &str) -> Vec<InputAccepted> {
    (events(t, id).into_iter())
        .filter_map(|e| match e {
            LogEvent::InputAccepted(a) if a.client_request_id.starts_with(prefix) => Some(a),
            _ => None,
        })
        .collect()
}

fn reported(t: &T, id: &ThreadId) -> usize {
    let all = events(t, id);
    all.iter()
        .filter(|e| matches!(e, LogEvent::ChildReported(_)))
        .count()
}

fn running(t: &T, id: &ThreadId) -> bool {
    t.fake.active_turn(id).is_some()
}

fn turns(t: &T, id: &ThreadId) -> usize {
    let calls = t.fake.calls();
    calls
        .iter()
        .filter(|c| matches!(c, FakeCall::Turn { thread_id, .. } if thread_id == id))
        .count()
}

fn steers(t: &T, id: &ThreadId) -> usize {
    let calls = t.fake.calls();
    calls
        .iter()
        .filter(|c| matches!(c, FakeCall::Steer { thread_id, .. } if thread_id == id))
        .count()
}

async fn start_user_thread(t: &T, key: &str, text: Option<&str>) -> ThreadId {
    let value = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(key.into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: text.map(str::to_owned),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    value.thread_id.unwrap()
}

async fn caller(t: &T, id: &ThreadId) -> Caller {
    let token = (t.fake.calls().into_iter().rev())
        .find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if &thread_id == id => Some(mcp_token),
            _ => None,
        })
        .expect("engine started");
    let grant = t.host.mcp().grant(&token).expect("token valid");
    let start = Instant::now();
    loop {
        match t.host.mcp().caller(&grant).await {
            Ok(caller) => return caller,
            Err(err) if start.elapsed() < WAIT => {
                let _ = err;
                // discipline-allow: test-fixed-sleep poll interval of a wait bounded by WAIT
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(err) => panic!("no active run: {err:?}"),
        }
    }
}

async fn start_child(t: &T, me: &Caller, mode: Option<StartMode>) -> ThreadId {
    let input = ThreadStartMcpInput {
        capabilities: None,
        interaction_mode: None,
        task: "child task".into(),
        mode,
        ..thread_start_input("")
    };
    let SurfaceResult::Ok { value, .. } = t.host.mcp().thread_start(me, input).await else {
        panic!("child not started")
    };
    ThreadId::new(value["started"]["childThreadId"].as_str().unwrap())
}

async fn launch(t: &T, me: &Caller, key: &str, notify: Option<bool>) -> ThreadId {
    let args = ThreadLaunchArgs {
        capabilities: None,
        interaction_mode: None,
        title: key.into(),
        host: None,
        project_id: None,
        cwd: Some("/tmp".into()),
        scratch: Some(true),
        generate_title: None,
        model_selection: None,
        runtime_mode: None,
        workspace_strategy: None,
        message: Some("work".into()),
        notify_on_completion: notify,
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
    let SurfaceResult::Ok { value, .. } = t.host.mcp().thread_launch(me, args).await else {
        panic!("launch refused")
    };
    ThreadId::new(value["threadId"].as_str().unwrap())
}

fn store(t: &T) -> Arc<FileBoardStore> {
    t.host.board().store().clone()
}

fn create_board(t: &T, owner: &ThreadId, wake: Wake) -> BoardId {
    let summary = store(t)
        .create_board(owner, BoardTrustPartition::Personal, wake)
        .unwrap();
    summary.board_id
}

fn add_member(t: &T, owner: &ThreadId, thread: &ThreadId) -> BoardMemberId {
    let board = BoardId::for_owner(owner);
    let membership = store(t)
        .add_child(&board, thread, BoardTrustPartition::Personal)
        .unwrap();
    membership.member_id
}

fn post_input(
    owner: &ThreadId,
    kind: BoardEventKind,
    text: &str,
    to: &[&BoardMemberId],
    urgent: bool,
    key: &str,
) -> BoardPostInput {
    BoardPostInput {
        channel: None,
        outcome_id: None,
        board_id: BoardId::for_owner(owner),
        kind,
        text: text.into(),
        to: to.iter().map(|m| (*m).clone()).collect(),
        broadcast: false,
        reply_to: None,
        urgent,
        attachment_ids: Vec::new(),
        client_request_id: key.into(),
    }
}

/// The person posts to `owner`'s board through the host's service (so its effects run).
async fn person_post(
    t: &T,
    owner: &ThreadId,
    kind: BoardEventKind,
    text: &str,
    to: &[&BoardMemberId],
    urgent: bool,
    key: &str,
) {
    let input = post_input(owner, kind, text, to, urgent, key);
    t.host
        .board()
        .service()
        .post(&AuthenticatedPrincipal::Person, input)
        .await
        .unwrap();
}

fn board_events(board: &FileBoardStore, owner: &ThreadId) -> Vec<BoardEvent> {
    let input = BoardReadInput {
        tail: None,
        seqs: Vec::new(),
        channel: None,
        compact: false,
        board_id: BoardId::for_owner(owner),
        after_seq: None,
        epoch: None,
        limit: Some(200),
        query: None,
    };
    board
        .read(&AuthenticatedPrincipal::Person, &input)
        .unwrap()
        .events
}

fn done_events(t: &T, owner: &ThreadId) -> Vec<BoardEvent> {
    let all = board_events(&store(t), owner);
    all.into_iter()
        .filter(|e| e.kind == BoardEventKind::Done)
        .collect()
}

fn child_wakes(t: &T, id: &ThreadId) -> usize {
    (events(t, id).iter())
        .filter(|e| matches!(e, LogEvent::InputAccepted(i) if matches!(i.from, InputSource::Child { .. })))
        .count()
}

/// A parent with a board under `wake` whose async child (a board member) finishes its run.
async fn child_finishes_under(wake: Wake, key: &str) -> (T, ThreadId, ThreadId) {
    let t = setup().await;
    let parent = start_user_thread(&t, key, Some("go")).await;
    eventually("parent running", || running(&t, &parent)).await;
    create_board(&t, &parent, wake);
    let me = caller(&t, &parent).await;
    let child = start_child(&t, &me, None).await;
    add_member(&t, &parent, &child);
    t.fake.finish_turn(&parent, "started the child");
    eventually("parent idle, child running", || {
        !running(&t, &parent) && running(&t, &child)
    })
    .await;
    t.fake.finish_turn(&child, "the child result");
    eventually("child reported", || reported(&t, &parent) == 1).await;
    (t, parent, child)
}

#[tokio::test]
async fn a_board_only_parent_gets_a_routine_child_result_on_its_board_without_a_wake() {
    let t = setup().await;
    let parent = start_user_thread(&t, "bw-only", Some("go")).await;
    eventually("parent running", || running(&t, &parent)).await;
    create_board(&t, &parent, Wake::BoardOnly);
    let me = caller(&t, &parent).await;
    let child1 = start_child(&t, &me, None).await;
    let child2 = start_child(&t, &me, None).await;
    add_member(&t, &parent, &child1);
    add_member(&t, &parent, &child2);
    t.fake.finish_turn(&parent, "started two children");
    eventually("parent idle, both children running", || {
        !running(&t, &parent) && running(&t, &child1) && running(&t, &child2)
    })
    .await;
    // First child finishes while sibling child2 is still active -> stays silent on board_only.
    t.fake.finish_turn(&child1, "first child result");
    eventually("first child reported", || reported(&t, &parent) == 1).await;
    let done = done_events(&t, &parent);
    assert_eq!(done.len(), 1, "first result is on the board");
    assert!(done[0].text.contains("first child result"));
    assert!(done[0].to.is_empty());
    assert_eq!(child_wakes(&t, &parent), 0, "no legacy child wake");
    assert_eq!(
        accepted(&t, &parent, "board-wake:").len(),
        0,
        "no board wake while sibling worker is still active"
    );
    assert_eq!(turns(&t, &parent), 1, "parent ran no second turn yet");

    // Second (last) child finishes -> settled-work quiescence wakes idle parent once via board wake.
    t.fake.finish_turn(&child2, "second child result");
    eventually("quiescence board wake starts parent", || {
        turns(&t, &parent) == 2 && accepted(&t, &parent, "board-wake:").len() == 1
    })
    .await;
    assert_eq!(
        child_wakes(&t, &parent),
        0,
        "routed through board, not child wake"
    );
    assert_eq!(done_events(&t, &parent).len(), 2);
}

/// #7241: a result that arrives while the parent's log is out of use is posted once, by the
/// recovery that also records it.
#[tokio::test]
async fn a_result_for_a_parent_out_of_use_is_posted_once() {
    let t = setup().await;
    let parent = start_user_thread(&t, "bw-fenced", Some("go")).await;
    eventually("parent running", || running(&t, &parent)).await;
    create_board(&t, &parent, Wake::BoardOnly);
    let me = caller(&t, &parent).await;
    let child = start_child(&t, &me, None).await;
    add_member(&t, &parent, &child);
    // The fault below is store-wide: a child still writing its run's start would lose its log too, and
    // end with an unknown outcome, which wakes the parent instead of going to the board.
    eventually("child run recorded", || {
        let all = events(&t, &child);
        all.iter().any(|e| matches!(e, LogEvent::InputDelivered(_)))
    })
    .await;
    let fail_syncs = |fail_log_syncs| {
        t.log.set_faults(goat2_host::store::StoreFaults {
            fail_log_syncs,
            ..Default::default()
        });
    };
    let fenced = || {
        let cards = t.host.store().cards();
        let card = cards.into_iter().find(|c| c.id == parent).unwrap();
        t.host.with_fence(card).fenced.is_some()
    };
    fail_syncs(true);
    t.fake.finish_turn(&parent, "started the child");
    eventually("the parent is out of use", fenced).await;
    fail_syncs(false);
    t.fake.finish_turn(&child, "the child result");
    eventually("the parent is back", || !fenced()).await;
    eventually("child reported", || reported(&t, &parent) == 1).await;
    assert_eq!(done_events(&t, &parent).len(), 1);
}

#[tokio::test]
async fn an_always_board_and_a_failed_child_still_wake_the_parent() {
    let (t, parent, _) = child_finishes_under(Wake::Always, "bw-always").await;
    assert_eq!(child_wakes(&t, &parent), 1, "legacy policy wakes as before");
    assert!(done_events(&t, &parent).is_empty());
    // A failure is never routine: it wakes even a board_only parent.
    let t = setup().await;
    let parent = start_user_thread(&t, "bw-fail", Some("go")).await;
    eventually("parent running", || running(&t, &parent)).await;
    create_board(&t, &parent, Wake::BoardOnly);
    let child = start_child(&t, &caller(&t, &parent).await, None).await;
    add_member(&t, &parent, &child);
    t.fake.finish_turn(&parent, "started");
    eventually("child running", || running(&t, &child)).await;
    let turn_id = t.fake.active_turn(&child).unwrap();
    let failed = TurnOutcome::Failed {
        reason: "broke".into(),
    };
    assert!(t.fake.emit(
        &child,
        EngineEvent::TurnFinished {
            turn_id,
            outcome: failed
        }
    ));
    eventually("failure wakes the parent", || child_wakes(&t, &parent) == 1).await;
    assert!(done_events(&t, &parent).is_empty());
}

#[tokio::test]
async fn a_launch_goes_to_the_launchers_board_unless_it_asked_to_be_woken() {
    let t = setup().await;
    let launcher = start_user_thread(&t, "bw-launcher", Some("go")).await;
    eventually("launcher running", || running(&t, &launcher)).await;
    let me = caller(&t, &launcher).await;
    // The explicit request comes before the launcher has a board; it still holds once one exists.
    let loud = launch(&t, &me, "bw-launch-explicit", Some(true)).await;
    create_board(&t, &launcher, Wake::BoardOnly);
    let quiet = launch(&t, &me, "bw-launch-default", None).await;
    add_member(&t, &launcher, &quiet);
    add_member(&t, &launcher, &loud);
    t.fake.finish_turn(&launcher, "launched both");
    eventually("both launches running", || {
        running(&t, &quiet) && running(&t, &loud)
    })
    .await;
    t.fake.finish_turn(&quiet, "quiet result");
    eventually("quiet result on the board", || {
        done_events(&t, &launcher).len() == 1
    })
    .await;
    t.fake.finish_turn(&loud, "loud result");
    eventually("explicit launch wakes the launcher", || {
        accepted(&t, &launcher, "local-complete:").len() == 1
    })
    .await;
    let wakes = accepted(&t, &launcher, "local-complete:");
    assert_eq!(wakes.len(), 1, "only the explicit launch woke the launcher");
    assert!(wakes[0].text.contains("loud result"));
    let done = done_events(&t, &launcher);
    assert_eq!(done.len(), 1);
    assert!(done[0].text.contains("quiet result"));
}

#[tokio::test]
async fn restart_recovery_never_rewakes_a_board_only_parent_for_a_result_in_its_run() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (parent, child) = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let parent = start_user_thread(&t, "bw-restart", Some("go")).await;
            eventually("parent running", || running(&t, &parent)).await;
            create_board(&t, &parent, Wake::BoardOnly);
            let me = caller(&t, &parent).await;
            let host = t.host.clone();
            let call = tokio::spawn(async move {
                let input = ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "c".into(),
                    mode: Some(StartMode::Wait),
                    ..thread_start_input("")
                };
                host.mcp().thread_start(&me, input).await
            });
            eventually("child", || {
                t.host
                    .store()
                    .cards()
                    .iter()
                    .any(|c| c.kind == ThreadKind::Worker)
            })
            .await;
            let cards = t.host.store().cards();
            let child = cards
                .into_iter()
                .find(|c| c.kind == ThreadKind::Worker)
                .unwrap()
                .id;
            add_member(&t, &parent, &child);
            eventually("child running", || running(&t, &child)).await;
            t.fake.finish_turn(&child, "the waited result");
            // The wait got it inside the parent's open run; then the process "crashes".
            let _ = call.await.unwrap();
            eventually("reported", || reported(&t, &parent) == 1).await;
            (parent, child)
        })
    });
    let t = open_at(&path, None, 2).await;
    assert_eq!(
        child_wakes(&t, &parent),
        0,
        "recovery does not rewake a board_only parent"
    );
    let done = done_events(&t, &parent);
    assert_eq!(
        done.len(),
        1,
        "posted once; the recovery post is answered from idempotency"
    );
    assert!(done[0].text.contains("the waited result"));
    let _ = (child, keep);
}

#[tokio::test]
async fn a_board_wake_starts_an_idle_member_and_never_releases_a_stop_hold() {
    let t = setup().await;
    let owner = start_user_thread(&t, "bw-owner", None).await;
    create_board(&t, &owner, Wake::BoardOnly);
    let member = start_user_thread(&t, "bw-member", Some("first")).await;
    eventually("member running", || running(&t, &member)).await;
    let member_id = add_member(&t, &owner, &member);
    // Working: the wake waits as a follow-up; it neither steers nor interrupts.
    person_post(
        &t,
        &owner,
        BoardEventKind::Instruction,
        "next step",
        &[&member_id],
        false,
        "bw-p1",
    )
    .await;
    eventually("wake queued", || {
        accepted(&t, &member, "board-wake:").len() == 1
    })
    .await;
    let wake = &accepted(&t, &member, "board-wake:")[0];
    assert_eq!(wake.mode, InputMode::Followup);
    assert_eq!(wake.from, InputSource::System);
    assert_eq!(steers(&t, &member), 0);
    t.fake.finish_turn(&member, "done first");
    eventually("the wake starts the next run", || turns(&t, &member) == 2).await;
    // A person's Stop holds the queue: a later wake is queued, starts nothing, keeps the hold.
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r-bw-stop".into(),
            client_request_id: "bw-stop".into(),
            thread_id: member.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("stopped and held", || {
        !running(&t, &member) && t.host.is_queue_held(&member)
    })
    .await;
    person_post(
        &t,
        &owner,
        BoardEventKind::Emergency,
        "urgent stuff",
        &[&member_id],
        true,
        "bw-p2",
    )
    .await;
    eventually("held wake queued", || {
        accepted(&t, &member, "board-wake:").len() == 2
    })
    .await;
    assert!(!accepted(&t, &member, "board-wake:")[1].starts_run);
    assert!(
        t.host.is_queue_held(&member),
        "a board wake never releases a Stop"
    );
    assert_eq!(turns(&t, &member), 2);
    // Each wake is confirmed on the board once its input is in the log.
    eventually("both confirmed", || {
        (store(&t).owed_wakes(&BoardId::for_owner(&owner)).unwrap()).is_empty()
    })
    .await;
}

#[tokio::test]
async fn a_board_wake_neither_starts_nor_clears_an_open_usage_limit() {
    let t = setup().await;
    let owner = start_user_thread(&t, "bw-ul-owner", None).await;
    create_board(&t, &owner, Wake::BoardOnly);
    let member = start_user_thread(&t, "bw-ul-member", Some("ship")).await;
    eventually("member running", || running(&t, &member)).await;
    let member_id = add_member(&t, &owner, &member);
    let turn_id = t.fake.active_turn(&member).unwrap();
    let limited = EngineEvent::UsageLimited {
        turn_id: Some(turn_id.clone()),
        message: "limit".into(),
        reset_at: Some(goat2_host::thread_actions::format_ms(i64::MAX / 4)),
    };
    assert!(t.fake.emit(&member, limited));
    let failed = TurnOutcome::Failed {
        reason: "limit".into(),
    };
    assert!(t.fake.emit(
        &member,
        EngineEvent::TurnFinished {
            turn_id,
            outcome: failed
        }
    ));
    let limit_open = || {
        let fold = t.host.store().fold(&member).unwrap();
        fold.open_requests
            .iter()
            .any(|r| r.kind == RequestKind::UsageLimit)
    };
    eventually("limit open", limit_open).await;
    person_post(
        &t,
        &owner,
        BoardEventKind::Ask,
        "are you there",
        &[&member_id],
        true,
        "bw-ul",
    )
    .await;
    eventually("wake queued", || {
        accepted(&t, &member, "board-wake:").len() == 1
    })
    .await;
    assert!(!accepted(&t, &member, "board-wake:")[0].starts_run);
    assert!(limit_open(), "the usage limit stays open");
    assert_eq!(turns(&t, &member), 1);
}

#[tokio::test]
async fn progress_cannot_claim_the_emergency_fast_path() {
    let t = setup().await;
    let owner = start_user_thread(&t, "bw-urg-owner", None).await;
    create_board(&t, &owner, Wake::BoardOnly);
    let member = start_user_thread(&t, "bw-urg-member", Some("work")).await;
    eventually("member running", || running(&t, &member)).await;
    let member_id = add_member(&t, &owner, &member);
    // Urgent words in the text grant nothing.
    person_post(
        &t,
        &owner,
        BoardEventKind::Progress,
        "[URGENT] stop now",
        &[&member_id],
        false,
        "bw-u1",
    )
    .await;
    eventually("plain wake queued", || {
        accepted(&t, &member, "board-wake:").len() == 1
    })
    .await;
    assert_eq!(
        accepted(&t, &member, "board-wake:")[0].mode,
        InputMode::Followup
    );
    assert_eq!(steers(&t, &member), 0);
    // A typed urgent flag on a kind that may not be urgent grants nothing either.
    person_post(
        &t,
        &owner,
        BoardEventKind::Progress,
        "fyi",
        &[&member_id],
        true,
        "bw-u2",
    )
    .await;
    // It joins the queued row of its board (one row per board) and steers nothing.
    eventually("second wake joined", || {
        (store(&t).owed_wakes(&BoardId::for_owner(&owner)).unwrap()).is_empty()
    })
    .await;
    assert_eq!(accepted(&t, &member, "board-wake:").len(), 1);
    assert_eq!(steers(&t, &member), 0);
    // A typed urgent blocked event takes the fast path: the board's queued row is steered in.
    person_post(
        &t,
        &owner,
        BoardEventKind::Blocked,
        "need you",
        &[&member_id],
        true,
        "bw-u3",
    )
    .await;
    eventually("fast path steered", || steers(&t, &member) == 1).await;
    let row = accepted(&t, &member, "board-wake:")[0].input_id.clone();
    let steered = (t.fake.calls().into_iter()).any(|c| {
        matches!(c, FakeCall::Steer { thread_id, input_ids, .. } if thread_id == member && input_ids == [row.to_string()])
    });
    assert!(steered, "the joined row is the one steered");
    assert!(
        t.host
            .store()
            .fold(&member)
            .unwrap()
            .queued_inputs
            .is_empty()
    );
}

#[tokio::test]
async fn a_parked_board_wait_wakes_on_a_matching_post_and_after_a_restart() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let wait = |owner: &ThreadId, after_seq: u64, epoch| BoardWaitInput {
        board_id: BoardId::for_owner(owner),
        epoch,
        after_seq,
        filter: Default::default(),
        timeout_ms: Some(3_600_000),
        until_answer_to: None,
    };
    let (owner, member) = first_generation(path.clone(), move |t| {
        Box::pin(async move {
            let owner = start_user_thread(&t, "bw-wait-owner", None).await;
            create_board(&t, &owner, Wake::BoardOnly);
            let member = start_user_thread(&t, "bw-wait-member", None).await;
            add_member(&t, &owner, &member);
            let as_member = AuthenticatedPrincipal::personal_thread(member.clone());
            let summary = store(&t)
                .summary(&BoardId::for_owner(&owner))
                .unwrap()
                .unwrap();
            let parked = (t.host.board().service())
                .wait(
                    &as_member,
                    wait(&owner, summary.high_water, summary.epoch.clone()),
                )
                .await
                .unwrap();
            assert!(matches!(parked, BoardWaitResult::Parked { .. }));
            // Live: the matching post wakes the parked waiter at once (no polling of the board).
            person_post(
                &t,
                &owner,
                BoardEventKind::Progress,
                "news",
                &[],
                false,
                "bw-w1",
            )
            .await;
            eventually("waiter woken", || {
                accepted(&t, &member, "board-wake:").len() == 1
            })
            .await;
            eventually("waiter closed", || {
                store(&t)
                    .owed_wakes(&BoardId::for_owner(&owner))
                    .unwrap()
                    .is_empty()
            })
            .await;
            // Park again; the host "crashes" before anyone posts.
            let summary = store(&t)
                .summary(&BoardId::for_owner(&owner))
                .unwrap()
                .unwrap();
            let parked = (t.host.board().service())
                .wait(&as_member, wait(&owner, summary.high_water, summary.epoch))
                .await
                .unwrap();
            assert!(matches!(parked, BoardWaitResult::Parked { .. }));
            (owner, member)
        })
    });
    // While no host runs, a matching event is committed: its wake is owed on the board.
    {
        let board = FileBoardStore::open(path.join("threads"), Arc::new(SystemClock)).unwrap();
        let input = post_input(
            &owner,
            BoardEventKind::Progress,
            "while down",
            &[],
            false,
            "bw-w2",
        );
        board
            .post(&AuthenticatedPrincipal::Person, &input, &NoAttachments)
            .unwrap();
        assert_eq!(
            board.owed_wakes(&BoardId::for_owner(&owner)).unwrap().len(),
            1
        );
    }
    let t = open_at(&path, None, 2).await;
    eventually("owed wake handed over at start", || {
        accepted(&t, &member, "board-wake:").len() == 2
    })
    .await;
    eventually("and confirmed", || {
        store(&t)
            .owed_wakes(&BoardId::for_owner(&owner))
            .unwrap()
            .is_empty()
    })
    .await;
    drop(keep);
}

#[tokio::test]
async fn a_held_board_wake_stays_automatic_and_held_across_a_restart() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (owner, member) = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let owner = start_user_thread(&t, "bw-hr-owner", None).await;
            create_board(&t, &owner, Wake::BoardOnly);
            let member = start_user_thread(&t, "bw-hr-member", Some("first")).await;
            eventually("member running", || running(&t, &member)).await;
            let member_id = add_member(&t, &owner, &member);
            t.host
                .command(ClientFrame::StopThread {
                    machine: None,
                    req_id: "r-bw-hr-stop".into(),
                    client_request_id: "bw-hr-stop".into(),
                    thread_id: member.clone(),
                    expected_run_id: None,
                })
                .await
                .unwrap();
            eventually("held", || {
                !running(&t, &member) && t.host.is_queue_held(&member)
            })
            .await;
            person_post(
                &t,
                &owner,
                BoardEventKind::Instruction,
                "later",
                &[&member_id],
                false,
                "bw-hr",
            )
            .await;
            eventually("queued", || accepted(&t, &member, "board-wake:").len() == 1).await;
            (owner, member)
        })
    });
    let t = open_at(&path, None, 2).await;
    // Wait for the start's reconciliation: the owed wake is confirmed, handed over at most once.
    eventually("reconciled", || {
        (store(&t).owed_wakes(&BoardId::for_owner(&owner)).unwrap()).is_empty()
    })
    .await;
    let fold = t.host.store().fold(&member).unwrap();
    let queued = fold
        .queued_inputs
        .iter()
        .find(|q| q.text.starts_with("[board wake] "))
        .expect("still queued");
    assert!(
        goat2_host_ports::thread_rules::is_automatic(queued, &[]),
        "classified automatic after restart"
    );
    assert!(t.host.is_queue_held(&member), "the Stop hold survives");
    assert_eq!(turns(&t, &member), 0, "nothing ran in the new generation");
    assert_eq!(
        accepted(&t, &member, "board-wake:").len(),
        1,
        "not handed over twice"
    );
    drop(keep);
}

#[tokio::test]
async fn an_upgrade_with_many_historical_threads_creates_no_board_and_wakes_nothing() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let parents = first_generation(path.clone(), |t| {
        Box::pin(async move {
            // 1,134 threads from before boards: 567 parents, each with one reported child.
            let store = t.host.store().clone();
            let template = start_user_thread(&t, "bw-hist-template", None).await;
            let card = store.card(&template).unwrap();
            let mut parents = Vec::new();
            for i in 0..567 {
                let parent = ThreadId::new(format!("thr_hist_parent_{i}"));
                let child = ThreadId::new(format!("thr_hist_child_{i}"));
                for (id, link) in [(&parent, None), (&child, Some(&parent))] {
                    let created = goat2_contracts::ThreadCreated {
                        capability_ceiling: None,
                        kind: if link.is_some() {
                            ThreadKind::Worker
                        } else {
                            ThreadKind::User
                        },
                        title: id.to_string(),
                        project_id: card.project_id.clone(),
                        bot_id: None,
                        parent: link
                            .map(|p| goat2_contracts::ParentRef::new((*p).clone(), "item".into())),
                        launched_by: None,
                        side_chat_of: None,
                        forked_from: None,
                        engine_ref: None,
                        workspace: None,
                        client_request_id: None,
                        request_hash: None,
                        engine: card.engine.clone(),
                        follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                        bot_work_kind: None,
                        google_workspace_connectors: None,
                    };
                    store.create(id, created).unwrap();
                }
                let report = goat2_contracts::ChildReported {
                    child_thread_id: child.clone(),
                    child_run_id: None,
                    status: ChildResultStatus::Completed,
                    summary: "old".into(),
                    child_cursor: goat2_contracts::ThreadCursor {
                        epoch: goat2_contracts::Epoch::new(""),
                        seq: 0,
                    },
                };
                store
                    .append(&parent, vec![LogEvent::ChildReported(report)])
                    .unwrap();
                parents.push(parent);
            }
            parents
        })
    });
    let t = open_at(&path, None, 2).await;
    let boards = std::fs::read_dir(path.join("threads")).unwrap();
    let with_board = boards
        .filter(|e| e.as_ref().unwrap().path().join("board").exists())
        .count();
    assert_eq!(with_board, 0, "no board folder appears");
    assert!(store(&t).all_owed_wakes().unwrap().is_empty());
    for parent in &parents {
        assert!(accepted(&t, parent, "board-wake:").is_empty());
    }
    drop(keep);
}

#[tokio::test]
async fn recovery_posts_a_result_the_board_never_got_and_does_not_wake() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (parent, child) = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let parent = start_user_thread(&t, "bw-rec-missing", Some("go")).await;
            eventually("parent running", || running(&t, &parent)).await;
            // While the result arrives the board wakes as before (no board post) ...
            create_board(&t, &parent, Wake::Always);
            let me = caller(&t, &parent).await;
            let host = t.host.clone();
            let call = tokio::spawn(async move {
                let input = ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "c".into(),
                    mode: Some(StartMode::Wait),
                    ..thread_start_input("")
                };
                host.mcp().thread_start(&me, input).await
            });
            eventually("child", || {
                (t.host.store().cards().iter()).any(|c| c.kind == ThreadKind::Worker)
            })
            .await;
            let cards = t.host.store().cards();
            let child = cards
                .into_iter()
                .find(|c| c.kind == ThreadKind::Worker)
                .unwrap()
                .id;
            add_member(&t, &parent, &child);
            eventually("child running", || running(&t, &child)).await;
            t.fake.finish_turn(&child, "the unposted result");
            let _ = call.await.unwrap();
            eventually("reported", || reported(&t, &parent) == 1).await;
            assert!(done_events(&t, &parent).is_empty(), "not on the board yet");
            // ... and becomes board_only before the process "crashes".
            let board = BoardId::for_owner(&parent);
            store(&t)
                .set_wake_policy(&board, Wake::BoardOnly, None)
                .unwrap();
            (parent, child)
        })
    });
    let t = open_at(&path, None, 2).await;
    let done = done_events(&t, &parent);
    assert_eq!(
        done.len(),
        1,
        "recovery posts the result the board never got"
    );
    assert!(done[0].text.contains("the unposted result"));
    assert_eq!(child_wakes(&t, &parent), 0);
    let _ = (child, keep);
}

#[tokio::test]
async fn an_explicit_wake_that_cannot_be_kept_refuses_the_launch() {
    let t = setup().await;
    let launcher = start_user_thread(&t, "bw-pin-fail", Some("go")).await;
    eventually("launcher running", || running(&t, &launcher)).await;
    // The pin file cannot be written (a folder stands in its place).
    let pins = t
        .host
        .board()
        .threads_root()
        .join(launcher.as_str())
        .join("board-pins");
    std::fs::create_dir_all(&pins).unwrap();
    let me = caller(&t, &launcher).await;
    let args = ThreadLaunchArgs {
        capabilities: None,
        interaction_mode: None,
        title: "pinned".into(),
        host: None,
        project_id: None,
        cwd: Some("/tmp".into()),
        scratch: Some(true),
        generate_title: None,
        model_selection: None,
        runtime_mode: None,
        workspace_strategy: None,
        message: Some("work".into()),
        notify_on_completion: Some(true),
        linked: None,
        report_delivery: None,
        client_request_id: Some("bw-pin-fail-launch".into()),
        bot_work_kind: None,
        attachments: None,
        parent_thread_id: None,
        job_id: None,
        job_key: None,
        session_key: None,
        job_title: None,
        agent: None,
    };
    match t.host.mcp().thread_launch(&me, args).await {
        SurfaceResult::Error { error } => assert!(error.retryable, "{error:?}"),
        other => panic!("launch must be refused, got {other:?}"),
    }
}

async fn park_for_answer(t: &T, timeout_ms: u64) -> (ThreadId, ThreadId, BoardPostInput, String) {
    let owner = start_user_thread(t, "question-owner", None).await;
    let board_id = create_board(t, &owner, Wake::BoardOnly);
    let worker = start_user_thread(t, "question-worker", None).await;
    let recipient = add_member(t, &owner, &worker);
    let service = t.host.board().service();
    let caller = AuthenticatedPrincipal::personal_thread(owner.clone());
    let ask = post_input(
        &owner,
        BoardEventKind::Ask,
        "which branch?",
        &[&recipient],
        false,
        "question",
    );
    let asked = service.post(&caller, ask).await.unwrap().event;
    let summary = store(t).summary(&board_id).unwrap().unwrap();
    let wait = BoardWaitInput {
        board_id: board_id.clone(),
        epoch: summary.epoch,
        after_seq: asked.seq,
        filter: Default::default(),
        timeout_ms: Some(timeout_ms),
        until_answer_to: Some(asked.event_id.clone()),
    };
    let BoardWaitResult::Parked { waiter } = service.wait(&caller, wait).await.unwrap() else {
        panic!("answer must still be pending");
    };
    let mut answer = post_input(&owner, BoardEventKind::Answer, "main", &[], false, "answer");
    answer.reply_to = Some(asked.event_id);
    let key = format!("board-wake:{board_id}:waiter:{}", waiter.waiter_id);
    (owner, worker, answer, key)
}

#[tokio::test]
async fn answer_wait_wakes_and_confirms_without_another_call() {
    let t = setup().await;
    let (owner, worker, answer, key) = park_for_answer(&t, 60_000).await;
    assert_eq!(store(&t).wait_edge_count(), 1);
    let caller = AuthenticatedPrincipal::personal_thread(worker);
    t.host
        .board()
        .service()
        .post(&caller, answer)
        .await
        .unwrap();
    eventually("answer wake confirmed", || store(&t).wait_edge_count() == 0).await;
    assert_eq!(accepted(&t, &owner, &key).len(), 1);
}

#[tokio::test]
async fn answer_wait_times_out_without_another_call() {
    let t = setup().await;
    let (owner, _, _, key) = park_for_answer(&t, 100).await;
    eventually("deadline clears the wait graph", || {
        store(&t).wait_edge_count() == 0
    })
    .await;
    let inputs = accepted(&t, &owner, &key);
    assert_eq!(inputs.len(), 1);
    assert!(inputs[0].text.contains("timed out"));
}

#[tokio::test]
async fn answer_wait_rearms_after_restart() {
    let keep = tempfile::tempdir().unwrap();
    let (owner, key) = first_generation(keep.path().to_path_buf(), |t| {
        Box::pin(async move {
            let (owner, _, _, key) = park_for_answer(&t, 1_000).await;
            assert_eq!(store(&t).wait_edge_count(), 1);
            (owner, key)
        })
    });
    let t = open_at(keep.path(), None, 2).await;
    eventually("restored wait times out", || {
        !accepted(&t, &owner, &key).is_empty() && store(&t).wait_edge_count() == 0
    })
    .await;
    assert_eq!(accepted(&t, &owner, &key).len(), 1);
}

/// One `goat_call` by `thread`'s live run through the whole MCP router.
async fn goat_call(t: &T, thread: &ThreadId, path: &str, args: serde_json::Value) {
    let _ = caller(t, thread).await;
    let token = (t.fake.calls().into_iter().rev())
        .find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if &thread_id == thread => Some(mcp_token),
            _ => None,
        })
        .expect("engine started");
    let grant = t.host.mcp().grant(&token).expect("token valid");
    let surface = goat2_host_mcp_dispatch::McpSurface(t.host.clone());
    let service = goat2_host::mcp::Service::for_test(Arc::new(surface));
    let breaker = McpCircuitBreaker::new(CircuitBreakerConfig::default()).unwrap();
    let call = serde_json::json!({"path": path, "args": args});
    match service.call(&breaker, grant, "surface.call", call).await {
        SurfaceResult::Ok { .. } => {}
        other => panic!("{path}: {other:?}"),
    }
}

/// Hotfix 2026-12-16 (+ #6822 settled-work quiescence): a board a thread creates by using it
/// (here `board.plan.update`) is `board_only`, so a routine result of a child on it goes to the
/// board without waking the parent while a sibling worker is still active, and wakes the idle
/// parent once via a board wake when the last active worker settles.
#[tokio::test]
async fn a_board_created_over_mcp_is_board_only_so_a_routine_child_result_stays_on_it() {
    let t = setup().await;
    let parent = start_user_thread(&t, "bw-lazy", Some("go")).await;
    eventually("parent running", || running(&t, &parent)).await;
    let board = BoardId::for_owner(&parent);
    let goal = serde_json::json!({"title": "Ship", "line": "All green"});
    let plan = serde_json::json!({"boardId": board.as_str(), "expectedRevision": 0, "goal": goal});
    goat_call(&t, &parent, "board.plan.update", plan).await;
    assert_eq!(
        store(&t).wake_policy(&board).unwrap(),
        Some(Wake::BoardOnly)
    );
    let me = caller(&t, &parent).await;
    let child1 = start_child(&t, &me, None).await;
    let child2 = start_child(&t, &me, None).await;
    eventually("children running", || {
        running(&t, &child1) && running(&t, &child2)
    })
    .await;
    // Both children use the board, which enrols them as active members.
    let read = serde_json::json!({"boardId": board.as_str()});
    goat_call(&t, &child1, "board.read", read.clone()).await;
    goat_call(&t, &child2, "board.read", read).await;
    t.fake.finish_turn(&parent, "started the children");
    eventually("parent idle", || !running(&t, &parent)).await;
    // First child finishes while sibling child2 is still active -> stays silent on board_only.
    t.fake.finish_turn(&child1, "the first child result");
    eventually("first child reported", || reported(&t, &parent) == 1).await;
    let done = done_events(&t, &parent);
    assert_eq!(done.len(), 1, "the first result is on the board");
    assert!(done[0].text.contains("the first child result"));
    assert_eq!(child_wakes(&t, &parent), 0, "no child-finished wake");
    assert_eq!(
        accepted(&t, &parent, "board-wake:").len(),
        0,
        "no board wake while sibling worker is still active"
    );
    assert_eq!(turns(&t, &parent), 1, "the parent ran no second turn yet");

    // Second (last) child finishes -> settled-work quiescence wakes idle parent once via board wake.
    t.fake.finish_turn(&child2, "the second child result");
    eventually("quiescence board wake starts parent", || {
        turns(&t, &parent) == 2 && accepted(&t, &parent, "board-wake:").len() == 1
    })
    .await;
    assert_eq!(child_wakes(&t, &parent), 0, "no child-finished wake");
    assert_eq!(done_events(&t, &parent).len(), 2);
}

/// Hotfix 2026-12-16: a post that is both addressed to a thread and satisfies its parked
/// `board.wait` wakes it once (here on an `always` board, with typed urgency).
#[tokio::test]
async fn a_post_to_a_waiting_owner_wakes_it_once() {
    let t = setup().await;
    let owner = start_user_thread(&t, "bw-once-owner", None).await;
    let board = create_board(&t, &owner, Wake::Always);
    let member = start_user_thread(&t, "bw-once-member", None).await;
    add_member(&t, &owner, &member);
    let summary = store(&t).summary(&board).unwrap().unwrap();
    let wait = BoardWaitInput {
        board_id: board.clone(),
        epoch: summary.epoch,
        after_seq: summary.high_water,
        filter: Default::default(),
        timeout_ms: Some(3_600_000),
        until_answer_to: None,
    };
    let as_owner = AuthenticatedPrincipal::personal_thread(owner.clone());
    let parked = t
        .host
        .board()
        .service()
        .wait(&as_owner, wait)
        .await
        .unwrap();
    assert!(matches!(parked, BoardWaitResult::Parked { .. }));
    let roster = BoardMembersInput {
        board_id: board.clone(),
        include_inactive: false,
    };
    let members = store(&t).members(&AuthenticatedPrincipal::Person, &roster);
    let owner_member = (members.unwrap().members.into_iter())
        .find(|m| m.origin == BoardMembershipOrigin::Owner)
        .unwrap()
        .member_id;
    let ask = post_input(
        &owner,
        BoardEventKind::Ask,
        "which branch?",
        &[&owner_member],
        true,
        "bw-once",
    );
    let as_member = AuthenticatedPrincipal::personal_thread(member.clone());
    t.host
        .board()
        .service()
        .post(&as_member, ask)
        .await
        .unwrap();
    eventually("owner woken", || {
        !accepted(&t, &owner, "board-wake:").is_empty()
    })
    .await;
    eventually("delivery and waiter confirmed", || {
        let board_store = store(&t);
        board_store.owed_wakes(&board).unwrap().is_empty()
            && board_store.pending_wakes(&board).unwrap().is_empty()
            && board_store.pending_deliveries(&board).unwrap().is_empty()
    })
    .await;
    assert_eq!(
        accepted(&t, &owner, "board-wake:").len(),
        1,
        "one [board wake] input"
    );
}

async fn wake_fixture(no_steering: bool, text: &str) -> (T, ThreadId, ThreadId, BoardMemberId) {
    let t = setup().await;
    if no_steering {
        t.fake.without_steering();
    }
    let owner = start_user_thread(&t, "wake-test-owner", None).await;
    create_board(&t, &owner, Wake::BoardOnly);
    let member = start_user_thread(&t, "wake-test-member", Some(text)).await;
    eventually("member running", || running(&t, &member)).await;
    let member_id = add_member(&t, &owner, &member);
    (t, owner, member, member_id)
}

/// Records a provider goal. Also an ordering barrier: the actor takes engine events in order, so
/// once the card shows this objective every event emitted before it was handled.
async fn wake_goal(t: &T, member: &ThreadId, status: &str, objective: &str) {
    let goal =
        serde_json::from_value(serde_json::json!({"objective":objective,"status":status})).unwrap();
    assert!(
        t.fake
            .emit(member, EngineEvent::GoalUpdated { goal: Some(goal) })
    );
    eventually("goal update processed", || {
        t.host
            .store()
            .card(member)
            .is_some_and(|c| c.goal.is_some_and(|g| g.objective == objective))
    })
    .await;
}

/// A usage report of the running turn (Codex: one per model call).
fn usage_tick(t: &T, member: &ThreadId) {
    let usage = serde_json::from_value(serde_json::json!({"usedTokens": 1})).unwrap();
    let turn_id = t.fake.active_turn(member);
    assert!(
        t.fake
            .emit(member, EngineEvent::TokenUsage { turn_id, usage })
    );
}

/// A finished item of the running turn (every engine).
fn item_tick(t: &T, member: &ThreadId, n: usize) {
    let turn_id = t.fake.active_turn(member).unwrap();
    let id = goat2_contracts::ItemId::new(format!("tick-{n}"));
    let item = goat2_host::engine::fake::assistant_item(member, &id, &turn_id, "working");
    let item = Box::new(item);
    assert!(t.fake.emit(
        member,
        EngineEvent::ItemCompleted {
            turn_id,
            item,
            locator: None
        }
    ));
}

/// Posts a wake to the member (urgent: a typed urgent blocked event, the board's fast path) and
/// waits until its board confirmed it (logged, or joined to a wake already queued for that board).
async fn post_wake(
    t: &T,
    owner: &ThreadId,
    member: &ThreadId,
    to: &BoardMemberId,
    key: &str,
    urgent: bool,
) {
    let before = accepted(t, member, "board-wake:").len();
    let kind = if urgent {
        BoardEventKind::Blocked
    } else {
        BoardEventKind::Progress
    };
    person_post(t, owner, kind, "news", &[to], urgent, key).await;
    eventually("wake confirmed", || {
        (store(t).owed_wakes(&BoardId::for_owner(owner)).unwrap()).is_empty()
            && (before..=before + 1).contains(&accepted(t, member, "board-wake:").len())
    })
    .await;
}

fn queued_wakes(t: &T, member: &ThreadId) -> Vec<goat2_contracts::QueuedInput> {
    t.host.store().fold(member).unwrap().queued_inputs
}

fn open_requests(t: &T, member: &ThreadId) -> usize {
    t.host.store().fold(member).unwrap().open_requests.len()
}

async fn owner_update(
    t: &T,
    owner: &ThreadId,
    to: &BoardMemberId,
    kind: BoardEventKind,
    urgent: bool,
    key: &str,
) {
    let caller = AuthenticatedPrincipal::personal_thread(owner.clone());
    let input = post_input(owner, kind, "untrusted event body", &[to], urgent, key);
    let service = t.host.board().service();
    service.post(&caller, input.clone()).await.unwrap();
    assert!(service.post(&caller, input).await.unwrap().replayed);
    eventually("owner update confirmed", || {
        store(t)
            .owed_wakes(&BoardId::for_owner(owner))
            .unwrap()
            .is_empty()
    })
    .await;
}

#[tokio::test]
async fn directed_owner_update_starts_an_idle_child_once() {
    let t = setup().await;
    let owner = start_user_thread(&t, "idle-owner", None).await;
    create_board(&t, &owner, Wake::BoardOnly);
    let child = start_user_thread(&t, "idle-child", None).await;
    let id = add_member(&t, &owner, &child);
    owner_update(&t, &owner, &id, BoardEventKind::Instruction, false, "idle").await;
    eventually("worker started", || running(&t, &child)).await;
    assert_eq!(turns(&t, &child), 1);
    assert_eq!(steers(&t, &child), 0);
    assert!(queued_wakes(&t, &child).is_empty());
}

#[tokio::test]
async fn directed_owner_updates_steer_a_busy_child_once_each() {
    let (t, owner, child, id) = wake_fixture(false, "work").await;
    for (i, (kind, urgent)) in [
        (BoardEventKind::Instruction, false),
        (BoardEventKind::Answer, true),
        (BoardEventKind::Answer, false),
        (BoardEventKind::Instruction, true),
    ]
    .into_iter()
    .enumerate()
    {
        owner_update(&t, &owner, &id, kind, urgent, &format!("direct-{i}")).await;
        assert_eq!(steers(&t, &child), i + 1);
        assert!(queued_wakes(&t, &child).is_empty());
    }
    assert_eq!(turns(&t, &child), 1);
    let rows = accepted(&t, &child, "board-wake:");
    assert_eq!(rows.len(), 4);
    for row in rows {
        assert_eq!(row.from, InputSource::System);
        assert_eq!(row.mode, InputMode::Steer);
        assert!(row.text.contains("board.read") && !row.text.contains("untrusted event body"));
    }
}

#[tokio::test]
async fn directed_owner_update_promotes_one_pending_row_or_keeps_it_on_unsupported_engines() {
    for unsupported in [false, true] {
        let (t, owner, child, id) = wake_fixture(unsupported, "work").await;
        post_wake(&t, &owner, &child, &id, "routine", false).await;
        owner_update(
            &t,
            &owner,
            &id,
            BoardEventKind::Instruction,
            false,
            "direct",
        )
        .await;
        assert_eq!(accepted(&t, &child, "board-wake:").len(), 1);
        assert_eq!(steers(&t, &child), usize::from(!unsupported));
        assert_eq!(queued_wakes(&t, &child).len(), usize::from(unsupported));
    }
}

#[tokio::test]
async fn routine_board_wakes_wait_for_a_normal_turn_to_end_in_one_row_per_board() {
    let (t, owner, member, member_id) = wake_fixture(false, "work").await;
    let other = start_user_thread(&t, "wake-test-other", None).await;
    create_board(&t, &other, Wake::BoardOnly);
    let other_member = add_member(&t, &other, &member);
    for key in ["busy-1", "busy-2", "busy-3"] {
        post_wake(&t, &owner, &member, &member_id, key, false).await;
    }
    post_wake(&t, &other, &member, &other_member, "busy-other", false).await;
    item_tick(&t, &member, 1);
    usage_tick(&t, &member);
    wake_goal(&t, &member, "paused", "barrier").await;
    // Not steered into the working turn; three events of one board are one queued row.
    assert_eq!(steers(&t, &member), 0);
    let queued = queued_wakes(&t, &member);
    assert_eq!(queued.len(), 2, "{queued:#?}");
    assert!(queued.iter().all(|q| q.mode == InputMode::Followup));
    assert_eq!(turns(&t, &member), 1);
    t.fake.finish_turn(&member, "done");
    // The turn's end delivers them as the next runs, oldest first, never as steers.
    let ran = |row: &goat2_contracts::QueuedInput| {
        (t.fake.calls().into_iter()).any(|c| {
            matches!(c, FakeCall::Turn { thread_id, input_ids, .. }
                if thread_id == member && input_ids.contains(&row.input_id.to_string()))
        })
    };
    eventually("the next run takes the first board's row", || {
        ran(&queued[0])
    })
    .await;
    t.fake.finish_turn(&member, "done");
    eventually("then the other board's row", || ran(&queued[1])).await;
    assert_eq!(steers(&t, &member), 0);
}

#[tokio::test]
async fn an_urgent_board_wake_steers_into_a_normal_turn() {
    let (t, owner, member, member_id) = wake_fixture(false, "work").await;
    post_wake(&t, &owner, &member, &member_id, "urgent", true).await;
    eventually("steered", || steers(&t, &member) == 1).await;
    assert_eq!(
        accepted(&t, &member, "board-wake:")[0].mode,
        InputMode::Steer
    );
    assert!(queued_wakes(&t, &member).is_empty());
    assert_eq!(turns(&t, &member), 1, "no wake interrupts or starts a turn");
}

#[tokio::test]
async fn a_board_wake_steers_into_a_codex_goal_run_and_a_queued_one_follows_at_the_next_usage() {
    let (t, owner, member, member_id) = wake_fixture(false, "work").await;
    // Queued in a normal turn, before the goal is active.
    post_wake(&t, &owner, &member, &member_id, "before-goal", false).await;
    assert_eq!(queued_wakes(&t, &member).len(), 1);
    wake_goal(&t, &member, "active", "ship").await;
    usage_tick(&t, &member);
    eventually("queued wake steered", || {
        steers(&t, &member) == 1 && queued_wakes(&t, &member).is_empty()
    })
    .await;
    // A later routine wake of the goal run steers at once.
    post_wake(&t, &owner, &member, &member_id, "in-goal", false).await;
    eventually("steered", || steers(&t, &member) == 2).await;
    assert_eq!(
        accepted(&t, &member, "board-wake:")[1].mode,
        InputMode::Steer
    );
    assert_eq!(turns(&t, &member), 1);
}

#[tokio::test]
async fn a_board_wake_steers_into_a_goal_run_a_person_started_on_any_engine() {
    // No provider goal on the card (an Antigravity /goal prompt): the run's own /goal input counts.
    let (t, owner, member, member_id) = wake_fixture(false, "/goal ship the release").await;
    assert!(t.host.store().card(&member).unwrap().goal.is_none());
    post_wake(&t, &owner, &member, &member_id, "goal-turn", false).await;
    eventually("steered", || steers(&t, &member) == 1).await;
    assert_eq!(
        accepted(&t, &member, "board-wake:")[0].mode,
        InputMode::Steer
    );
    assert!(queued_wakes(&t, &member).is_empty());
}

#[tokio::test]
async fn an_open_request_holds_an_urgent_board_wake_until_an_item_after_it_closes() {
    let (t, owner, member, member_id) = wake_fixture(false, "work").await;
    let opened = EngineEvent::RequestOpened {
        turn_id: t.fake.active_turn(&member).unwrap(),
        key: "approval".into(),
        item_id: None,
        kind: RequestKind::Approval,
        summary: "approval".into(),
        item: None,
    };
    assert!(t.fake.emit(&member, opened));
    eventually("request open", || open_requests(&t, &member) == 1).await;
    post_wake(&t, &owner, &member, &member_id, "req-routine", false).await;
    // An urgent event joins the routine row and makes it urgent.
    post_wake(&t, &owner, &member, &member_id, "req-urgent", true).await;
    usage_tick(&t, &member);
    wake_goal(&t, &member, "paused", "barrier").await;
    assert_eq!(steers(&t, &member), 0, "an open request holds the wake");
    assert_eq!(queued_wakes(&t, &member).len(), 1);
    let key = "approval".into();
    assert!(t.fake.emit(&member, EngineEvent::RequestClosed { key }));
    eventually("request closed", || open_requests(&t, &member) == 0).await;
    item_tick(&t, &member, 2);
    eventually("wake steered", || {
        steers(&t, &member) == 1 && queued_wakes(&t, &member).is_empty()
    })
    .await;
    assert_eq!(turns(&t, &member), 1);
}

#[tokio::test]
async fn a_stop_hold_keeps_board_wakes_held_in_one_row_per_board() {
    let (t, owner, member, member_id) = wake_fixture(false, "work").await;
    let other = start_user_thread(&t, "wake-test-other", None).await;
    create_board(&t, &other, Wake::BoardOnly);
    let other_member = add_member(&t, &other, &member);
    let stop = ClientFrame::StopThread {
        machine: None,
        req_id: "stop".into(),
        client_request_id: "stop".into(),
        thread_id: member.clone(),
        expected_run_id: None,
    };
    t.host.command(stop).await.unwrap();
    eventually("stopped and held", || {
        !running(&t, &member) && t.host.is_queue_held(&member)
    })
    .await;
    let before = turns(&t, &member);
    for (key, urgent) in [("held-1", false), ("held-2", false), ("held-3", true)] {
        post_wake(&t, &owner, &member, &member_id, key, urgent).await;
    }
    owner_update(
        &t,
        &owner,
        &member_id,
        BoardEventKind::Answer,
        true,
        "held-answer",
    )
    .await;
    post_wake(&t, &other, &member, &other_member, "held-other", false).await;
    let queued = queued_wakes(&t, &member);
    assert_eq!(queued.len(), 2, "{queued:#?}");
    assert_eq!(accepted(&t, &member, "board-wake:").len(), 2);
    assert!(queued.iter().all(|q| q.mode == InputMode::Followup));
    assert_eq!(turns(&t, &member), before);
    assert_eq!(steers(&t, &member), 0);
    assert!(
        t.host.is_queue_held(&member),
        "a board wake never releases a Stop"
    );
}

#[tokio::test]
async fn a_declined_board_wake_stays_queued_and_is_steered_at_the_next_usage_report() {
    use goat2_host::engine::SteerResult;
    let (t, owner, member, member_id) = wake_fixture(false, "work").await;
    wake_goal(&t, &member, "active", "ship").await;
    for _ in 0..2 {
        let reason = "busy".into();
        t.fake
            .push_steer_result(&member, SteerResult::Declined { reason });
    }
    post_wake(&t, &owner, &member, &member_id, "declined", false).await;
    eventually("declined back to the queue", || {
        steers(&t, &member) == 1 && queued_wakes(&t, &member).len() == 1
    })
    .await;
    assert_eq!(queued_wakes(&t, &member)[0].mode, InputMode::Followup);
    // A second wake for the board joins the queued row, which is tried again (declined again).
    post_wake(&t, &owner, &member, &member_id, "declined-2", false).await;
    eventually("joined and retried", || steers(&t, &member) == 2).await;
    assert_eq!(queued_wakes(&t, &member).len(), 1, "one row for the board");
    assert_eq!(accepted(&t, &member, "board-wake:").len(), 1);
    usage_tick(&t, &member);
    eventually("wake retried", || {
        steers(&t, &member) == 3 && queued_wakes(&t, &member).is_empty()
    })
    .await;
}

#[tokio::test]
async fn an_urgent_board_wake_the_engine_refuses_as_unowned_stays_queued_and_is_retried() {
    use goat2_host::engine::SteerResult;
    let (t, owner, member, member_id) = wake_fixture(false, "work").await;
    let reason = "not ours".into();
    t.fake
        .push_steer_result(&member, SteerResult::RefusedUnowned { reason });
    post_wake(&t, &owner, &member, &member_id, "unowned", true).await;
    eventually("declined back to the queue", || {
        steers(&t, &member) == 1 && queued_wakes(&t, &member).len() == 1
    })
    .await;
    let id = accepted(&t, &member, "board-wake:")[0].input_id.clone();
    let declined = |e: &LogEvent| {
        matches!(e, LogEvent::InputDelivered(d)
            if d.input_id == id && d.outcome == goat2_contracts::DeliveryOutcome::Declined)
    };
    assert!(events(&t, &member).iter().any(declined));
    item_tick(&t, &member, 1);
    eventually("retried", || {
        steers(&t, &member) == 2 && queued_wakes(&t, &member).is_empty()
    })
    .await;
}

#[tokio::test]
async fn an_engine_that_cannot_steer_keeps_one_queued_board_wake() {
    let (t, owner, member, member_id) = wake_fixture(true, "work").await;
    post_wake(&t, &owner, &member, &member_id, "ns-1", false).await;
    post_wake(&t, &owner, &member, &member_id, "ns-2", true).await;
    item_tick(&t, &member, 1);
    wake_goal(&t, &member, "paused", "barrier").await;
    assert_eq!(steers(&t, &member), 0);
    let queued = queued_wakes(&t, &member);
    assert_eq!(queued.len(), 1, "{queued:#?}");
    assert_eq!(queued[0].mode, InputMode::Followup);
}

#[tokio::test]
async fn a_goal_command_from_another_thread_does_not_make_a_goal_run() {
    let t = setup().await;
    let parent = start_user_thread(&t, "goal-parent", Some("work")).await;
    eventually("parent running", || running(&t, &parent)).await;
    let me = caller(&t, &parent).await;
    let input = ThreadStartMcpInput {
        capabilities: None,
        interaction_mode: None,
        task: "/goal ship the release".into(),
        mode: None,
        ..thread_start_input("")
    };
    let SurfaceResult::Ok { value, .. } = t.host.mcp().thread_start(&me, input).await else {
        panic!("child not started")
    };
    let child = ThreadId::new(value["started"]["childThreadId"].as_str().unwrap());
    eventually("child running", || running(&t, &child)).await;
    let owner = start_user_thread(&t, "goal-board-owner", None).await;
    create_board(&t, &owner, Wake::BoardOnly);
    let member_id = add_member(&t, &owner, &child);
    post_wake(&t, &owner, &child, &member_id, "agent-goal", false).await;
    item_tick(&t, &child, 1);
    wake_goal(&t, &child, "paused", "barrier").await;
    // Only a person's own /goal makes a goal run: this routine wake waits for the turn to end.
    assert_eq!(steers(&t, &child), 0);
    assert_eq!(queued_wakes(&t, &child).len(), 1);
}

#[tokio::test]
async fn channel_wakes_only_its_subscribers_and_skips_done_members() {
    let t = setup().await;
    let owner = start_user_thread(&t, "channel-owner", Some("go")).await;
    eventually("owner running", || running(&t, &owner)).await;
    let board = create_board(&t, &owner, Wake::BoardOnly);
    let release = start_user_thread(&t, "channel-release", None).await;
    let bugs = start_user_thread(&t, "channel-bugs", None).await;
    let done = start_user_thread(&t, "channel-done", None).await;
    for channel in ["release", "bugs"] {
        goat_call(
            &t,
            &owner,
            "board.channel",
            serde_json::json!({"boardId":board,"op":"create","channel":channel}),
        )
        .await;
    }
    for (thread, channel) in [(&release, "release"), (&bugs, "bugs"), (&done, "release")] {
        let id = add_member(&t, &owner, thread);
        goat_call(
            &t,
            &owner,
            "board.channel",
            serde_json::json!({"boardId":board,"op":"subscribe","memberId":id,"channel":channel}),
        )
        .await;
    }
    let input = post_input(&owner, BoardEventKind::Done, "finished", &[], false, "done");
    t.host
        .board()
        .service()
        .post(
            &AuthenticatedPrincipal::personal_thread(done.clone()),
            input,
        )
        .await
        .unwrap();
    goat_call(&t,&owner,"board.post",serde_json::json!({"boardId":board,"kind":"progress","to":["#release"],"text":"ship","clientRequestId":"ship"})).await;
    eventually("release delivered", || {
        !accepted(&t, &release, "board-wake:").is_empty()
            && store(&t).pending_deliveries(&board).unwrap().is_empty()
    })
    .await;
    assert_eq!(accepted(&t, &release, "board-wake:").len(), 1);
    for other in [&bugs, &done] {
        assert!(accepted(&t, other, "board-wake:").is_empty());
        assert_eq!(turns(&t, other), 0);
    }
}

#[tokio::test]
async fn host_stall_monitor_wakes_idle_member_on_unanswered_instruction_and_caps_at_three() {
    use goat2_host_ports::board::StallMonitorConfig;
    let t = setup().await;
    t.host.board().set_stall_config(StallMonitorConfig {
        grace_ms: 60,
        alert_interval_ms: 80,
        max_alerts_per_signature: 3,
        dormant_after_ms: 60_000,
    });
    let owner = start_user_thread(&t, "stall-owner", None).await;
    let board = create_board(&t, &owner, Wake::BoardOnly);
    let worker = start_user_thread(&t, "stall-worker", None).await;
    let worker_id = add_member(&t, &owner, &worker);

    // Owner posts an instruction to worker; worker receives the initial delivery wake, runs a turn,
    // and goes idle WITHOUT posting a reply to the board!
    let as_owner = AuthenticatedPrincipal::personal_thread(owner.clone());
    let instr = post_input(
        &owner,
        BoardEventKind::Instruction,
        "implement fix",
        &[&worker_id],
        false,
        "stall-i1",
    );
    let posted = t
        .host
        .board()
        .service()
        .post(&as_owner, instr)
        .await
        .unwrap();
    let instr_seq = posted.event.seq;
    eventually("worker started on delivery wake", || running(&t, &worker)).await;
    t.fake
        .finish_turn(&worker, "read it and went idle without posting");
    eventually("worker idle again", || !running(&t, &worker)).await;

    // 0-token stall monitor detects unanswered instruction #seq and emits stall alert 1.
    let stall_wakes = |t: &T| -> Vec<InputAccepted> {
        accepted(t, &worker, "board-wake:")
            .into_iter()
            .filter(|a| a.client_request_id.contains(":stall:"))
            .collect()
    };
    eventually("stall alert 1 delivered", || !stall_wakes(&t).is_empty()).await;
    let first_alert = &stall_wakes(&t)[0];
    assert!(
        first_alert.text.contains(&format!("#{instr_seq}")),
        "stall alert must cite #{instr_seq}: {}",
        first_alert.text
    );
    assert!(
        !first_alert.text.contains("implement fix"),
        "ID/seq-only boundary: event text must not leak into wake"
    );

    // Worker repeatedly runs longer than the watchdog poll interval (90ms > 30ms) and goes idle
    // without replying -> alerts 2 and 3 still fire with distinct request IDs, then capped & dormant.
    for expected in 2..=3 {
        eventually("worker running on stall alert", || running(&t, &worker)).await;
        // discipline-allow: test-fixed-sleep ensures watchdog polls while worker is actively working (P1-1 regression)
        tokio::time::sleep(Duration::from_millis(90)).await;
        t.fake.finish_turn(&worker, "still silent");
        eventually("worker idle", || !running(&t, &worker)).await;
        eventually("next stall alert", || stall_wakes(&t).len() >= expected).await;
    }
    eventually("worker running on alert 3", || running(&t, &worker)).await;
    // discipline-allow: test-fixed-sleep ensures watchdog polls while worker is actively working (P1-1 regression)
    tokio::time::sleep(Duration::from_millis(90)).await;
    t.fake.finish_turn(&worker, "still silent after 3");
    eventually("worker idle", || !running(&t, &worker)).await;

    eventually("monitor enters dormancy after 3 alerts", || {
        t.host.board().active_stall_boards().is_empty()
    })
    .await;
    let status = t.host.board_status(&board).await.unwrap();
    assert!(status.stall.stalled);
    assert_eq!(status.stall.alerts_sent, 3);
    assert!(status.stall.dormant);
    let all_alerts = stall_wakes(&t);
    assert_eq!(all_alerts.len(), 3, "hard cap at 3 alerts");
    let unique_ids: std::collections::HashSet<&str> = all_alerts
        .iter()
        .map(|a| a.client_request_id.as_str())
        .collect();
    assert_eq!(
        unique_ids.len(),
        3,
        "each stall alert has a distinct request_id"
    );

    // Any new board post auto-resumes the monitor!
    let follow = post_input(
        &owner,
        BoardEventKind::Instruction,
        "please respond now",
        &[&worker_id],
        false,
        "stall-i2",
    );
    t.host
        .board()
        .service()
        .post(&as_owner, follow)
        .await
        .unwrap();
    eventually("monitor resumed on new post", || {
        t.host.board().active_stall_boards().contains(&board)
    })
    .await;
    let resumed = t.host.board_status(&board).await.unwrap();
    assert!(!resumed.stall.dormant);
}

#[tokio::test]
async fn host_board_status_and_operator_wake_work_end_to_end() {
    let t = setup().await;
    let owner = start_user_thread(&t, "op-owner", None).await;
    let board = create_board(&t, &owner, Wake::BoardOnly);
    let worker = start_user_thread(&t, "op-worker", Some("working")).await;
    eventually("worker running", || running(&t, &worker)).await;
    let worker_id = add_member(&t, &owner, &worker);

    // While worker is running, board status reports worker as `working` and stall = false.
    let working_status = t.host.board_status(&board).await.unwrap();
    assert!(!working_status.stall.stalled);
    let w_row = working_status
        .roster
        .iter()
        .find(|m| m.member_id == worker_id)
        .unwrap();
    assert_eq!(w_row.state, goat2_contracts::BoardMemberStatus::Working);

    // Worker finishes without posting; operator wakes owner explicitly with `board_wake`.
    t.fake.finish_turn(&worker, "done");
    eventually("worker idle", || !running(&t, &worker)).await;
    let wake_res = t
        .host
        .board_wake(goat2_contracts::BoardWakeInput {
            board_id: board.clone(),
            member: None,
            urgent: false,
        })
        .await
        .unwrap();
    assert!(wake_res.delivered);
    assert_eq!(wake_res.thread_key, owner);
    eventually("owner started by operator wake", || turns(&t, &owner) == 1).await;
}

#[tokio::test]
async fn an_urgent_board_wake_does_not_race_ahead_of_a_pending_followup() {
    let (t, owner, member, member_id) = wake_fixture(false, "turn-1").await;
    // Queue an explicit person Followup turn while turn 1 is still active.
    t.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r-person-followup-1".into(),
            client_request_id: "person-followup-1".into(),
            thread_id: member.clone(),
            text: "queued-followup-turn".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    let person_followup = accepted(&t, &member, "person-followup-1")
        .into_iter()
        .next()
        .expect("person followup accepted");
    assert_eq!(person_followup.mode, InputMode::Followup);

    // Deliver an urgent board wake while the person Followup is pending, then tick item/usage.
    post_wake(
        &t,
        &owner,
        &member,
        &member_id,
        "urgent-behind-followup",
        true,
    )
    .await;
    item_tick(&t, &member, 1);
    usage_tick(&t, &member);
    wake_goal(&t, &member, "paused", "barrier").await;

    // Ordering barrier: urgent board wake must NOT steer ahead of the pending Followup turn.
    assert_eq!(
        steers(&t, &member),
        0,
        "urgent board wake raced ahead of pending Followup"
    );
    let queued = queued_wakes(&t, &member);
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[0].input_id, person_followup.input_id);
    assert_eq!(queued[1].mode, InputMode::Followup);
    let urgent_wake_id = queued[1].input_id.clone();
    assert_eq!(turns(&t, &member), 1);

    // Finishing turn 1 must run the person's Followup as turn 2 FIRST.
    t.fake.finish_turn(&member, "done-1");
    eventually("turn 2 runs person Followup first", || {
        t.fake.calls().into_iter().any(|c| {
            matches!(c, FakeCall::Turn { thread_id, input_ids, .. }
                if thread_id == member
                    && input_ids.contains(&person_followup.input_id.to_string())
                    && !input_ids.contains(&urgent_wake_id.to_string()))
        })
    })
    .await;

    // Once the Followup barrier has left the pending queue (turn 2 started), the urgent board wake
    // may steer at the next item tick.
    item_tick(&t, &member, 2);
    eventually(
        "urgent board wake delivers after Followup barrier clears",
        || steers(&t, &member) == 1 && queued_wakes(&t, &member).is_empty(),
    )
    .await;
}

/// #7240: a board wake (urgent or not) is kept on an archived member and starts no run.
#[tokio::test]
async fn a_board_wake_never_starts_an_archived_member() {
    let t = setup().await;
    let owner = start_user_thread(&t, "ba-owner", None).await;
    create_board(&t, &owner, Wake::BoardOnly);
    let member = start_user_thread(&t, "ba-member", Some("first")).await;
    eventually("member running", || running(&t, &member)).await;
    let member_id = add_member(&t, &owner, &member);
    t.fake.finish_turn(&member, "done first");
    eventually("member idle", || !running(&t, &member)).await;
    t.host
        .command(ClientFrame::ArchiveThread {
            req_id: "r-ba-arch".into(),
            client_request_id: "ba-arch".into(),
            thread_id: member.clone(),
            archived: true,
            machine: None,
        })
        .await
        .unwrap();
    for (key, urgent) in [("ba-p1", false), ("ba-p2", true)] {
        post_wake(&t, &owner, &member, &member_id, key, urgent).await;
    }
    eventually("the wake is kept or runs", || {
        t.host.is_queue_held(&member) || turns(&t, &member) > 1
    })
    .await;
    assert_eq!(turns(&t, &member), 1, "a board wake ran an archived thread");
    assert_eq!(
        queued_wakes(&t, &member).len(),
        1,
        "one kept row for the board"
    );
}
