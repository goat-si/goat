//! Fake-clock tests of the bot work ledger and its watchdog (Wave 3 S3b).

use crate::bot::HostBots as _;
use std::sync::Arc;

use goat2_contracts::{
    BotId, ChildReported, ChildResultStatus, ChildStarted, EngineConfig, InputSource, ItemId,
    LatestRunOutcome, LaunchLineage, LaunchLineageKind, LaunchLineageVia, LogEvent, ModelSelection,
    ParentRef, ProjectText, ProviderInstanceId, RequestId, RequestKind, RequestOpened,
    RequestOrigin, RunId, RuntimeMode, ThreadCard, ThreadCursor, ThreadId, ThreadKind,
};

use super::watchdog::{self, Notice, WatchdogAlert, scan};
use super::work_ledger::{
    self, Admission, Observed, Promotion, RemoteSettled, WorkConfig, WorkLedger, WorkOrigin,
    WorkRequest, WorkState,
};
use super::{decisions, routing};
use crate::core::{Host, HostOptions};

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const T0: i64 = 1_800_000_000_000;

fn bot(id: &str) -> BotId {
    BotId::new(id)
}

fn thread(id: &str) -> ThreadId {
    ThreadId::new(id)
}

fn req(bot_id: &str, key: &str, origin: WorkOrigin) -> WorkRequest {
    WorkRequest {
        bot_id: bot(bot_id),
        work_key: key.into(),
        target_machine: Some("mac-studio".into()),
        task: format!("do {key}"),
        origin,
        resume: false,
        request_id: None,
        remote: false,
    }
}

/// Start `key` for bot `b` and bind it to thread `t`.
fn started(l: &mut WorkLedger, b: &str, key: &str, t: &str, now: i64) {
    assert_eq!(
        l.request(req(b, key, WorkOrigin::Bot), now),
        Admission::Start {
            work_key: work_ledger::normalize_work_key(key)
        }
    );
    assert!(l.bind(&bot(b), key, &thread(t), now));
}

// --- maxLanes FIFO ---------------------------------------------------------------------------

// --- STOPPED_AGAIN -------------------------------------------------------------------------------

// --- JOINED_NOTE ---------------------------------------------------------------------------------

// --- Watchdog ------------------------------------------------------------------------------------

// --- Persistence ---------------------------------------------------------------------------------

// --- On a real host ------------------------------------------------------------------------------

async fn test_host(dir: &std::path::Path) -> Host {
    test_host_with_fake(dir).await.0
}

async fn test_host_with_fake(
    dir: &std::path::Path,
) -> (Host, Arc<crate::engine::fake::FakeEngine>) {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let fake = Arc::new(crate::engine::fake::FakeEngine::new(
        crate::engine::fake::FakeScript {
            auto_finish: false,
            ..Default::default()
        },
    ));
    let mut opts = HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    // These tests drive the watchdog by hand with a fake clock: no supervisor of their own, and
    // a bot's delegation goes through the ledger only where a test turns it on (ADMISSION_ON).
    opts.bot_watchdog = false;
    let host = Host::open(
        opts,
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, fake)
}

fn engine() -> EngineConfig {
    EngineConfig {
        interaction_mode: None,
        provider_instance_id: ProviderInstanceId::new("codex"),
        model_selection: ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: "gpt-6.1-terra".into(),
            options: None,
        },
        runtime_mode: RuntimeMode::FullAccess,
        cwd: "/tmp".into(),
    }
}

/// The main bot, its thread and a worker it started (registered on the bot's log).
fn worker(host: &Host, title: &str) -> (BotId, ThreadId, ThreadCard) {
    let main = host.bots_snapshot()[0].clone();
    let card = crate::core::commands::create_thread(
        host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            title: title.into(),
            bot_id: None,
            parent: Some(ParentRef {
                thread_id: main.session_thread_id.clone(),
                by_item_id: ItemId::new(format!("item-{title}")),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine(),
        },
    )
    .unwrap();
    host.append(
        &main.session_thread_id,
        vec![LogEvent::ChildStarted(ChildStarted {
            child_thread_id: card.id.clone(),
            task: title.into(),
            by_item_id: ItemId::new(format!("item-{title}")),
        })],
    )
    .unwrap();
    (main.bot_id, main.session_thread_id, card)
}

fn running(card: &ThreadCard) -> ThreadCard {
    let mut c = card.clone();
    c.active_run_id = Some(RunId::new("run-1"));
    c
}

fn ended(card: &ThreadCard, outcome: LatestRunOutcome) -> ThreadCard {
    let mut c = card.clone();
    c.active_run_id = None;
    c.latest_run_outcome = Some(outcome);
    c
}

fn input_ids(host: &Host, thread: &ThreadId) -> Vec<String> {
    host.store()
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(a) => Some(a.client_request_id),
            _ => None,
        })
        .collect()
}

/// A worker the main bot started with `thread.launch` (no child registration).
fn launched(host: &Host, title: &str) -> (ThreadId, ThreadCard) {
    let bot_thread = host.bots_snapshot()[0].session_thread_id.clone();
    let card = crate::core::commands::create_thread(
        host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::User,
            title: title.into(),
            bot_id: None,
            parent: None,
            launched_by: Some(LaunchLineage {
                kind: LaunchLineageKind::Launch,
                thread_id: ProjectText::parse(bot_thread.as_str()).unwrap(),
                environment_id: None,
                environment_label: None,
                thread_title: Some("GOAT".into()),
                via: Some(LaunchLineageVia::ThreadLaunch),
                work_kind: None,
                run_id: None,
            }),
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine(),
        },
    )
    .unwrap();
    (bot_thread, card)
}

/// What the launcher's log gets: the worker's own `origin.report` (`status`) or, with `run`,
/// the completion watcher's wake for that run (`local-complete:<corr>:<run>`), both framed by
/// the real [crate::mcp::remote_dispatch::frame_remote_report_block].
async fn child_report(
    host: &Host,
    launcher: &ThreadId,
    child: &ThreadId,
    status: crate::api::OriginReportStatus,
    run: Option<&str>,
) {
    use goat2_host_peer::rpc::OriginReportSource;
    let (key, source) = match run {
        Some(run) => (
            format!("local-complete:corr:{run}"),
            OriginReportSource::Runtime,
        ),
        None => (
            format!("local-report:corr:{}", crate::util::new_id("k")),
            OriginReportSource::Agent,
        ),
    };
    let text = crate::mcp::remote_dispatch::frame_remote_report_block(
        "local",
        "corr",
        child.as_str(),
        None,
        status,
        "summary: ]: completed (quoted, not a header)",
        source,
    );
    let input = crate::core::actor::NewInput {
        context_records: Vec::new(),
        caller_run: None,
        from: InputSource::Child {
            thread_id: child.clone(),
        },
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        text,
        attachments: Vec::new(),
        mode: None,
        client_request_id: key,
        model_override: None,
    };
    crate::core::commands::ask(host, launcher, |tx| {
        crate::core::actor::Msg::Wake(input, tx)
    })
    .await
    .unwrap();
}

/// A running card whose run `run` started now (real clock: the launcher's log lines are).
fn running_since_now(card: &ThreadCard, run: &str) -> ThreadCard {
    let mut c = card.clone();
    c.active_run_id = Some(RunId::new(run));
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    c.active_run_started_at = Some(serde_json::from_value(serde_json::json!(now)).unwrap());
    c
}

async fn tick_ms() {
    // Report times are compared with the run start at millisecond precision.
    // discipline-allow: test-fixed-sleep advances the wall clock past one millisecond so report times order after the run start
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
}

/// A whole run of `thread` written to its log (`run.started` .. `run.finished`) now.
fn whole_run(host: &Host, thread: &ThreadId, run: &str, finished: goat2_contracts::RunFinished) {
    host.append(
        thread,
        vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: RunId::new(run),
            input_ids: Vec::new(),
            generation: 1,
            engine_ref: None,
        })],
    )
    .unwrap();
    host.append(thread, vec![LogEvent::RunFinished(finished)])
        .unwrap();
}

fn finished(
    run: &str,
    outcome: goat2_contracts::RunOutcome,
    by_person: bool,
) -> goat2_contracts::RunFinished {
    goat2_contracts::RunFinished {
        run_id: RunId::new(run),
        outcome,
        stopped_by: by_person.then_some(goat2_contracts::StoppedBy::Person),
        reason: None,
        token_usage: None,
        model_unavailable: None,
    }
}

/// `n` filler lines on `thread`'s log (a long run).
fn filler(host: &Host, thread: &ThreadId, n: usize) {
    let lines = (0..n)
        .map(|i| {
            LogEvent::UserNotified(goat2_contracts::UserNotified {
                stall: None,
                run_id: None,
                kind: goat2_contracts::NotifyKind::Ack,
                text: format!("working {i}"),
                source: None,
            })
        })
        .collect();
    host.append(thread, lines).unwrap();
}

fn started_line(host: &Host, thread: &ThreadId, run: &str) {
    host.append(
        thread,
        vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: RunId::new(run),
            input_ids: Vec::new(),
            generation: 1,
            engine_ref: None,
        })],
    )
    .unwrap();
}

// --- Pre-activation blockers (goat2_bot_redesign.md, GOAT2_BOT_WATCHDOG) ---------------------

/// The runs of `t` whose ended entries still wait for their reports, sorted.
fn pending_runs(host: &Host, t: &ThreadId) -> Vec<String> {
    work_ledger::with(host, |l| {
        let mut runs: Vec<String> = l
            .entries
            .iter()
            .filter(|e| e.thread_id.as_ref() == Some(t) && e.state == WorkState::Ended)
            .filter_map(|e| e.run.as_ref().map(|r| r.run_id.clone()))
            .collect();
        runs.sort();
        runs
    })
}

/// The host's `child.reported` line for run `run` of a registered worker, on its bot's log.
fn child_reported(host: &Host, bot_thread: &ThreadId, child: &ThreadId, run: Option<&str>) {
    host.append(
        bot_thread,
        vec![LogEvent::ChildReported(ChildReported {
            child_thread_id: child.clone(),
            child_run_id: run.map(RunId::new),
            status: ChildResultStatus::Completed,
            summary: "done".into(),
            child_cursor: ThreadCursor {
                epoch: host.store().thread_epoch(child).unwrap(),
                seq: 1,
            },
        })],
    )
    .unwrap();
}

fn silent_deaths(alerts: &[WatchdogAlert]) -> Vec<ThreadId> {
    let mut dead: Vec<ThreadId> = alerts
        .iter()
        .filter_map(|a| match a {
            WatchdogAlert::SilentDeath { thread_id, .. } => Some(thread_id.clone()),
            _ => None,
        })
        .collect();
    dead.sort();
    dead
}

/// The bot's own thread as an MCP caller in a run.
fn bot_caller(host: &Host, bot_thread: &ThreadId) -> crate::api::Caller {
    let run = RunId::new("run_bot_1");
    host.runtime_update(bot_thread, |rt| {
        rt.kind = Some(ThreadKind::Bot);
        rt.active_run = Some(run.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    crate::api::Caller {
        process_generation: 1,
        thread_id: bot_thread.clone(),
        run_id: run,
        kind: ThreadKind::Bot,
    }
}

fn ok_value(out: crate::api::SurfaceResult) -> serde_json::Value {
    match out {
        crate::api::SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected ok: {other:?}"),
    }
}

fn error_reason(out: crate::api::SurfaceResult) -> String {
    match out {
        crate::api::SurfaceResult::Error { error } => error.reason,
        other => panic!("expected an error: {other:?}"),
    }
}

// --- Review round 1 (P1s) -------------------------------------------------------------------

// --- Remote work and the default-on switch (Wave 6, goat2_bot_redesign.md GOAT2_BOT_WATCHDOG) ---

fn remote_req(key: &str, request: &str) -> WorkRequest {
    WorkRequest {
        bot_id: bot("b"),
        work_key: key.into(),
        target_machine: Some("peer-b".into()),
        task: format!("do {key}"),
        origin: WorkOrigin::Bot,
        resume: false,
        request_id: Some(request.into()),
        remote: true,
    }
}

fn start_key(key: &str) -> Admission {
    Admission::Start {
        work_key: work_ledger::normalize_work_key(key),
    }
}

fn stall_notices(host: &Host, thread: &ThreadId) -> Vec<goat2_contracts::UserNotified> {
    host.store()
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::UserNotified(n) if n.stall.is_some() => Some(n),
            _ => None,
        })
        .collect()
}

async fn stall_send(host: &Host, thread: &ThreadId, key: &str) {
    use goat2_contracts::{ClientFrame, InputMode};
    crate::api::WsHost::command(
        host,
        ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: format!("req-{key}"),
            client_request_id: key.into(),
            thread_id: thread.clone(),
            text: key.into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        },
    )
    .await
    .unwrap();
}

async fn stall_active(host: &Host, thread: &ThreadId, previous: Option<&RunId>) -> ThreadCard {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let card = host.store().card(thread).unwrap();
            if card
                .active_run_id
                .as_ref()
                .is_some_and(|run| Some(run) != previous)
            {
                break card;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("worker run starts")
}

async fn stall_engine_started(
    fake: &crate::engine::fake::FakeEngine,
    thread: &ThreadId,
    previous: Option<&str>,
) -> String {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if let Some(turn) = fake.active_turn(thread)
                && Some(turn.as_str()) != previous
            {
                break turn;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("fake engine started")
}

fn stall_stop_frame(thread: &ThreadId, run: &RunId, key: &str) -> goat2_contracts::ClientFrame {
    goat2_contracts::ClientFrame::WorkStallStop {
        req_id: format!("req-{key}"),
        client_request_id: key.into(),
        thread_id: thread.clone(),
        run_id: run.clone(),
        last_activity_at: "2027-01-15T08:00:00.000Z".into(),
    }
}

fn open_request(host: &Host, thread: &ThreadId, id: &str, kind: RequestKind) {
    let request = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        code_cell_approval: None,
        opened_at: None,
        request_id: RequestId::new(id),
        run_id: None,
        item_id: None,
        kind,
        summary: "Waiting".into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Agent),
        expires_at: None,
        secret: None,
        handoff: None,
    };
    host.append(thread, vec![LogEvent::RequestOpened(request)])
        .unwrap();
}

/// A thread-level usage-limit request with the given expiry and context.
fn open_usage_limit(
    host: &Host,
    thread: &ThreadId,
    id: &str,
    expires_at: Option<&str>,
    context: Option<&str>,
) {
    let request = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        code_cell_approval: None,
        opened_at: None,
        request_id: RequestId::new(id),
        run_id: None,
        item_id: None,
        kind: RequestKind::UsageLimit,
        summary: "Usage limit reached.".into(),
        context: context.map(str::to_owned),
        options: None,
        recommended: None,
        item: None,
        origin: None,
        expires_at: expires_at.map(str::to_owned),
        secret: None,
        handoff: None,
    };
    host.append(thread, vec![LogEvent::RequestOpened(request)])
        .unwrap();
}

fn close_request(host: &Host, thread: &ThreadId, id: &str) {
    host.append(
        thread,
        vec![LogEvent::RequestResolved(
            goat2_contracts::RequestResolved {
                request_id: RequestId::new(id),
                outcome: goat2_contracts::RequestOutcome::Withdrawn,
                option_id: None,
                text: None,
                answers: None,
            },
        )],
    )
    .unwrap();
}

fn row_state(host: &Host, bot: &BotId, thread: &ThreadId) -> goat2_contracts::BotWorkState {
    watchdog::work_rows(host, bot)
        .into_iter()
        .find(|r| r.thread_id.as_ref() == Some(thread))
        .expect("a row for the worker")
        .state
}

fn usage_limit_wait(
    class: goat2_contracts::ProviderFailureClass,
    reset_at: Option<&str>,
) -> goat2_contracts::ProviderWait {
    goat2_contracts::ProviderWait {
        state: goat2_contracts::ProviderWaitState::Retrying,
        run_id: RunId::new("run-1"),
        failure: Some(goat2_contracts::ProviderFailure {
            class,
            message: "Claude API rate limit error.".into(),
            code: Some("api_error_429".into()),
            retryable: Some(true),
            reset_at: reset_at.map(|at| Some(at.to_owned())),
            log: None,
        }),
        retry: Some(goat2_contracts::ProviderRetry {
            attempt: 1,
            max_attempts: None,
            retry_delay_ms: None,
        }),
        since: goat2_contracts::IsoDateTime("2027-01-15T08:30:00.000Z".into()),
        next_retry_at: None,
        gives_up_at: None,
    }
}

mod lanes;

mod supervision;

mod recovery;

mod remote_work;

mod stall_and_remote;

mod work_rows;
