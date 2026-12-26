//! Moved from host-core cadence tests; this test needs bot services.

use crate::api::WsHost;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::scheduled_tasks::{
    CreateTaskRequest, LastRunStatus, ScheduledTaskService, StoredNotificationPolicy,
    StoredSchedule, TaskView,
};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;
use goat2_contracts::{
    ClientFrame, DeliveryOutcome, InputMode, LogEvent, ModelSelection, ThreadId,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

const HOUR: i64 = 60 * 60_000;

fn request(schedule: StoredSchedule, bound: Option<&str>) -> CreateTaskRequest {
    CreateTaskRequest {
        project_id: "default".to_owned(),
        title: "Routine".to_owned(),
        prompt: "Check the inbox".to_owned(),
        enabled: true,
        bound_thread_id: bound.map(str::to_owned),
        fresh_session: false,
        schedule,
        notification_policy: StoredNotificationPolicy::AllRuns,
        webhook_secret: None,
        webhook_signature_secret_ref: None,
        creator_model_selection: None,
        creator_runtime_mode: None,
        creator_cwd: None,
        ..Default::default()
    }
}

async fn open_host(auto_finish: bool) -> (tempfile::TempDir, Host, FakeEngine) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish,
        ..FakeScript::default()
    });
    let host = Host::open(
        {
            let mut opts = HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "tok".into(),
                dir.path().display().to_string(),
            );
            opts.bot_runtime = Some(crate::BotService::FACTORY);
            opts.with_scheduler_runner(Arc::new(goat2_host_scheduler::SchedulerDispatch))
        },
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (dir, host, fake)
}

async fn wait_turn(fake: &FakeEngine, thread: &ThreadId) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while fake.active_turn(thread).is_none() {
        // discipline-allow: test-wall-clock deadline of a bounded wait loop (moved verbatim from goat2-host-core)
        assert!(Instant::now() < deadline, "scheduled turn did not start");
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait loop (moved verbatim from goat2-host-core)
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn wait_settled(svc: &ScheduledTaskService, id: &str) -> TaskView {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let view = svc.get_task_view(id).unwrap().unwrap();
        if !matches!(
            view.last_run_status,
            LastRunStatus::Running | LastRunStatus::Never
        ) {
            return view;
        }
        // discipline-allow: test-wall-clock deadline of a bounded wait loop (moved verbatim from goat2-host-core)
        assert!(Instant::now() < deadline, "scheduled run did not settle");
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait loop (moved verbatim from goat2-host-core)
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_for_line(
    host: &Host,
    thread: &ThreadId,
    what: &str,
    hit: impl Fn(&LogEvent) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let lines = host.store().read_after(thread, 0).unwrap();
        if lines.iter().any(|line| hit(&line.event)) {
            return;
        }
        // discipline-allow: test-wall-clock deadline of a bounded wait loop (moved verbatim from goat2-host-core)
        assert!(Instant::now() < deadline, "{what} never reached the log");
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait loop (moved verbatim from goat2-host-core)
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn create_bot_thread(host: &Host, key: &str) -> ThreadId {
    let reply = host
        .command(ClientFrame::CreateBot {
            runtime_mode: None,
            final_confirm: None,
            machine: None,
            req_id: format!("req-{key}"),
            client_request_id: format!("cid-{key}"),
            name: "Routine Bot".into(),
            purpose: "Runs routines".into(),
            face: goat2_contracts::BotFace {
                shape: "circle".into(),
                color: "#225588".into(),
                goat: false,
                image_url: None,
                image_crop: None,
            },
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6-astra".into(),
                options: None,
            },
            approved_fallbacks: None,
        })
        .await
        .unwrap();
    host.bot(&reply.bot_id.unwrap()).unwrap().session_thread_id
}

async fn person_says(host: &Host, thread: &ThreadId, key: &str, text: &str, mode: InputMode) {
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: format!("req-{key}"),
        client_request_id: format!("cid-{key}"),
        thread_id: thread.clone(),
        text: text.into(),
        mode,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
}

#[tokio::test]
/// A person's message is never left in silence (the rule this test kept since W3-Routines S3a), and a bare marker is no
/// answer either (goat2_fix-bot-codex-no-response): the person hears that the bot finished without a reply.
async fn a_person_message_to_a_bot_gets_an_honest_line_never_a_bare_marker() {
    let (_dir, host, fake) = open_host(false).await;
    let thread = create_bot_thread(&host, "direct-bot").await;

    // Direct: the person's own message answered with only a marker gets the honest line.
    person_says(
        &host,
        &thread,
        "direct",
        "Anything for me today?",
        InputMode::Followup,
    )
    .await;
    wait_turn(&fake, &thread).await;
    assert!(fake.finish_turn(&thread, "nothing_to_do"));
    wait_for_line(
        &host,
        &thread,
        "the direct answer",
        |e| matches!(e, LogEvent::UserNotified(n) if n.text == crate::bot::guards::SESSION_NO_REPLY),
    )
    .await;

    // Mixed: a person steers into a routine run; the run's answer is still owed to them.
    let svc = host.scheduled_tasks();
    let created = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: HOUR as u64,
            },
            Some(thread.as_str()),
        ))
        .unwrap();
    host.run_scheduled_task_now(&created.scheduled_task_id, None)
        .await
        .unwrap();
    wait_turn(&fake, &thread).await;
    person_says(
        &host,
        &thread,
        "steer",
        "Also check the backups",
        InputMode::Steer,
    )
    .await;
    wait_for_line(
        &host,
        &thread,
        "the steered message",
        |e| matches!(e, LogEvent::InputDelivered(d) if d.outcome != DeliveryOutcome::Refused),
    )
    .await;
    assert!(fake.finish_turn(&thread, "[SILENT]"));
    wait_settled(svc, &created.scheduled_task_id).await;
    // The mixed run's line is the second one (the first answered the direct message).
    let no_reply_lines = |lines: &[goat2_contracts::LogLine]| {
        lines
            .iter()
            .filter(|l| matches!(&l.event, LogEvent::UserNotified(n) if n.text == crate::bot::guards::SESSION_NO_REPLY))
            .count()
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let lines = loop {
        let lines = host.store().read_after(&thread, 0).unwrap();
        if no_reply_lines(&lines) == 2 {
            break lines;
        }
        // discipline-allow: test-wall-clock deadline of a bounded wait loop
        assert!(
            Instant::now() < deadline,
            "the mixed run's line never reached the log"
        );
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait loop
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert!(
        !lines.iter().any(|l| matches!(&l.event, LogEvent::UserNotified(n) if n.text == "nothing_to_do" || n.text == "[SILENT]")),
        "a bare marker never reaches the person"
    );
    host.shutdown().await;
}
