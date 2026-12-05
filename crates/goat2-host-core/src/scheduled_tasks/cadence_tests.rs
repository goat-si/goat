//! Deterministic simulations (fake `ScheduleClock`) for routine quiet endings, failure backoff,
//! the top-of-hour stagger and `activeHours` (W3-Routines S3a).

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use chrono::{TimeZone, Utc};
use goat2_contracts::{
    ClientFrame, DeliveryOutcome, InputMode, LogEvent, ModelSelection, NotifyKind, RuntimeMode,
    ThreadId, ThreadKind, UserNotified,
};

use crate::api::WsHost;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

use super::quiet::is_silent_reply;
use super::{
    CreateTaskRequest, LastRunRecord, LastRunStatus, STAGGER_WINDOW_MS, ScheduleClock,
    ScheduleError, ScheduleStore, ScheduledTaskService, StoredActiveHours,
    StoredNotificationPolicy, StoredSchedule, StoredTiming, TaskView, UpdateTaskRequest,
    compute_next_run_for, compute_next_run_ms, stagger_offset_ms,
};

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;
const MISSING_THREAD: &str = "thr_routine_target_gone";

fn clock_at(ms: i64) -> (Arc<AtomicI64>, ScheduleClock) {
    let now = Arc::new(AtomicI64::new(ms));
    let read = Arc::clone(&now);
    (now, Arc::new(move || read.load(Ordering::SeqCst)))
}

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
    Utc.with_ymd_and_hms(y, mo, d, h, mi, 0)
        .unwrap()
        .timestamp_millis()
}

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
    }
}

fn fixed(time_of_day: &str) -> StoredSchedule {
    StoredSchedule::FixedTime {
        time_of_day: time_of_day.to_owned(),
        weekdays: None,
    }
}

fn window(start: &str, end: &str, timezone: Option<&str>, exact: bool) -> StoredTiming {
    StoredTiming {
        exact_timing: exact,
        active_hours: Some(StoredActiveHours {
            start: start.to_owned(),
            end: end.to_owned(),
            timezone: timezone.map(str::to_owned),
        }),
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
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "tok".into(),
            dir.path().display().to_string(),
        ),
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (dir, host, fake)
}

async fn reopen_host(path: &std::path::Path) -> Host {
    let (store, _) = LaneAStore::open(path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = Host::open(
        HostOptions::new(
            path.to_path_buf(),
            1,
            "tok".into(),
            path.display().to_string(),
        ),
        Arc::new(store),
        Arc::new(fake),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host
}

async fn start_user_thread(host: &Host, key: &str) -> ThreadId {
    host.command(ClientFrame::StartThread {
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: format!("req-{key}"),
        client_request_id: format!("cid-{key}"),
        kind: ThreadKind::User,
        title: Some("Routine target".into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6-astra".into(),
            options: None,
        }),
        runtime_mode: Some(RuntimeMode::FullAccess),
        cwd: Some("/tmp".into()),
        text: None,
        mode: None,
        workspace_strategy: None,
        project_id: None,
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

async fn wait_turn(fake: &FakeEngine, thread: &ThreadId) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while fake.active_turn(thread).is_none() {
        assert!(Instant::now() < deadline, "scheduled turn did not start");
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
        assert!(Instant::now() < deadline, "scheduled run did not settle");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn notified_texts(host: &Host, thread: &ThreadId) -> Vec<String> {
    host.inner
        .store
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::UserNotified(n) => Some(n.text),
            _ => None,
        })
        .collect()
}

fn unread(host: &Host, thread: &ThreadId) -> bool {
    crate::bot::attention::serve(host, host.inner.store.card(thread).unwrap()).unread
}

// ① [SILENT] / nothing_to_do ------------------------------------------------------------------

#[tokio::test]
async fn missed_notice_retries_after_append_failure_and_restart() {
    let (dir, host, _) = open_host(false).await;
    let bot = host
        .bots()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .unwrap();
    let path = dir.path().join("outbox-test");
    std::fs::create_dir_all(&path).unwrap();
    let (_, clock) = clock_at(utc(2026, 12, 1, 9, 0));
    let svc = ScheduledTaskService::open(&path, Some(clock.clone())).unwrap();
    let task = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: MIN as u64,
            },
            Some(bot.session_thread_id.as_str()),
        ))
        .unwrap();
    let due = svc
        .get_task(&task.scheduled_task_id)
        .unwrap()
        .unwrap()
        .next_run_at_ms
        .unwrap();
    *super::runner::FAIL_MISSED_APPEND.lock().unwrap() = Some(task.scheduled_task_id.clone());
    assert_eq!(svc.fire_due_for_test(&host, due + DAY).await, 0);
    assert!(notified_texts(&host, &bot.session_thread_id).is_empty());
    drop(svc);
    host.shutdown().await;
    drop(host);
    let host = reopen_host(dir.path()).await;
    let svc = ScheduledTaskService::open(&path, Some(clock)).unwrap();
    let (mut live, _) = host.watch(&bot.session_thread_id);
    svc.start_background(&host);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let crate::api::ThreadLive::Line(line) = live.recv().await.unwrap()
                && matches!(&line.event, LogEvent::UserNotified(n) if n.routine_missed.as_ref().is_some_and(|m| m.scheduled_task_id == task.scheduled_task_id)) {
                break;
            }
        }
    }).await.expect("restart should deliver the pending notice");
    assert_eq!(notified_texts(&host, &bot.session_thread_id).len(), 1);
    assert_eq!(svc.fire_due_for_test(&host, due + DAY).await, 0);
    assert_eq!(notified_texts(&host, &bot.session_thread_id).len(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn missed_notice_does_not_duplicate_after_ack_failure_and_restart() {
    let (dir, host, _) = open_host(false).await;
    let bot = host
        .bots()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .unwrap();
    let path = dir.path().join("outbox-ack-test");
    std::fs::create_dir_all(&path).unwrap();
    let (_, clock) = clock_at(utc(2026, 12, 1, 9, 0));
    let svc = ScheduledTaskService::open(&path, Some(clock.clone())).unwrap();
    let task = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: MIN as u64,
            },
            Some(bot.session_thread_id.as_str()),
        ))
        .unwrap();
    let due = svc
        .get_task(&task.scheduled_task_id)
        .unwrap()
        .unwrap()
        .next_run_at_ms
        .unwrap();
    *super::runner::FAIL_MISSED_ACK.lock().unwrap() = Some(task.scheduled_task_id.clone());
    assert_eq!(svc.fire_due_for_test(&host, due + DAY).await, 0);
    assert_eq!(notified_texts(&host, &bot.session_thread_id).len(), 1);
    drop(svc);
    host.shutdown().await;
    drop(host);
    let host = reopen_host(dir.path()).await;
    let svc = ScheduledTaskService::open(&path, Some(clock)).unwrap();
    assert_eq!(svc.fire_due_for_test(&host, due + DAY).await, 0);
    assert_eq!(notified_texts(&host, &bot.session_thread_id).len(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn missed_notice_retry_does_not_scan_older_log_pages() {
    let (_dir, host, _) = open_host(false).await;
    let bot = host
        .bots()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .unwrap();
    let prior = LogEvent::UserNotified(UserNotified {
        routine_missed: None,
        stall: None,
        run_id: None,
        kind: NotifyKind::Result,
        text: "prior history".into(),
        source: None,
    });
    host.append(&bot.session_thread_id, vec![prior; 384])
        .unwrap();
    let (_, clock) = clock_at(utc(2026, 12, 1, 9, 0));
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();
    let task = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: MIN as u64,
            },
            Some(bot.session_thread_id.as_str()),
        ))
        .unwrap();
    let due = svc
        .get_task(&task.scheduled_task_id)
        .unwrap()
        .unwrap()
        .next_run_at_ms
        .unwrap();
    *super::runner::MISSED_SCAN_PAGES.lock().unwrap() =
        Some((bot.session_thread_id.to_string(), 0));
    assert_eq!(svc.fire_due_for_test(&host, due + DAY).await, 0);
    let (_, pages) = super::runner::MISSED_SCAN_PAGES
        .lock()
        .unwrap()
        .take()
        .unwrap();
    assert_eq!(pages, 0, "pre-existing pages are not read");
    let count = host.inner.store.read_after(&bot.session_thread_id, 0).unwrap().into_iter().filter(|l| matches!(&l.event, LogEvent::UserNotified(n) if n.routine_missed.as_ref().is_some_and(|m| m.scheduled_task_id == task.scheduled_task_id))).count();
    assert_eq!(count, 1);
    host.shutdown().await;
}

#[tokio::test]
async fn missed_bot_routine_records_one_notice_and_serves_its_view() {
    let (_dir, host, fake) = open_host(false).await;
    assert!(WsHost::serves_routine_missed(&host));
    assert!(!crate::bot::guards::may_send(
        &host,
        &goat2_contracts::RunId::new("notice-test"),
        NotifyKind::Notice,
    ));
    let bot = host
        .bots()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .unwrap();
    let served = host
        .scheduled_tasks()
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: DAY as u64,
            },
            Some(bot.session_thread_id.as_str()),
        ))
        .unwrap();
    let listed = host
        .command(ClientFrame::ListScheduledTasks {
            req_id: "routine-view".into(),
            client_request_id: "routine-view".into(),
            project_id: None,
        })
        .await
        .unwrap();
    assert_eq!(
        listed
            .scheduled_tasks
            .unwrap()
            .into_iter()
            .find(|t| t.scheduled_task_id == served.scheduled_task_id)
            .unwrap()
            .routine_mode
            .as_ref()
            .map(|mode| mode.as_str()),
        Some("check_in")
    );
    let user = start_user_thread(&host, "missed-user").await;
    let t0 = utc(2026, 12, 1, 9, 0);
    let (_, clock) = clock_at(t0);
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();
    let schedule = StoredSchedule::Interval {
        every_ms: MIN as u64,
    };
    let bot_task = svc
        .create_task(request(
            schedule.clone(),
            Some(bot.session_thread_id.as_str()),
        ))
        .unwrap();
    let user_task = svc
        .create_task(request(schedule, Some(user.as_str())))
        .unwrap();
    let view = super::view_for_host(&host, bot_task.clone());
    assert_eq!(view.routine_mode.as_deref(), Some("check_in"));
    let user_view = super::view_for_host(&host, user_task);
    assert_eq!(user_view.routine_mode, None);
    let user_wire: goat2_contracts::ScheduledTaskView = user_view.into();
    assert!(
        serde_json::to_value(user_wire)
            .unwrap()
            .get("activeHours")
            .is_none()
    );
    let timed = svc
        .set_task_timing(
            &bot_task.scheduled_task_id,
            None,
            window("08:00", "18:00", Some("UTC"), true),
        )
        .unwrap();
    let wire: goat2_contracts::ScheduledTaskView = super::view_for_host(&host, timed).into();
    let hours = wire.active_hours.unwrap();
    assert_eq!(
        (
            hours.start.as_str(),
            hours.end.as_str(),
            hours.timezone.as_deref()
        ),
        ("08:00", "18:00", Some("UTC"))
    );
    let due = svc
        .get_task(&bot_task.scheduled_task_id)
        .unwrap()
        .unwrap()
        .next_run_at_ms
        .unwrap();
    assert_eq!(svc.fire_due_for_test(&host, due + DAY).await, 0);
    assert_eq!(svc.fire_due_for_test(&host, due + DAY).await, 0);
    let records: Vec<_> = host
        .inner
        .store
        .read_after(&bot.session_thread_id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::UserNotified(n) if n.kind == NotifyKind::Notice => Some(n),
            _ => None,
        })
        .collect();
    assert_eq!(records.len(), 1);
    assert!(!records[0].text.contains("GOAT was off"));
    assert!(
        !crate::bot::brief::tail(&host, &bot.session_thread_id, &[])
            .contains(&crate::bot::brief::Said::Bot(records[0].text.clone()))
    );
    assert!(!crate::core::inbox_feed::touches_inbox(
        &LogEvent::UserNotified(records[0].clone())
    ));
    assert_eq!(
        records[0].source,
        Some(goat2_contracts::NotificationSource::Routine)
    );
    assert_eq!(
        records[0]
            .routine_missed
            .as_ref()
            .unwrap()
            .scheduled_task_id,
        bot_task.scheduled_task_id
    );
    assert!(notified_texts(&host, &user).is_empty());
    assert!(fake.active_turn(&bot.session_thread_id).is_none());
    host.shutdown().await;
}

#[test]
fn silent_markers_match_whole_replies_and_never_quoted_text() {
    for silent in [
        "[SILENT]",
        "  [SILENT]\n",
        "[SILENT] nothing changed since the last check",
        "nothing_to_do",
        "[NOTHING_TO_DO]",
        "  nothing_to_do\n",
    ] {
        assert!(is_silent_reply(silent), "{silent:?} should be silent");
    }
    for spoken in [
        "The flag \"[SILENT]\" was checked and found 3 errors",
        "Found 3 errors. [SILENT]",
        "[SILENTLY] changed",
        "nothing_to_do: 2 failing checks",
        "There is nothing_to_do here except fix the build",
        "",
    ] {
        assert!(!is_silent_reply(spoken), "{spoken:?} must be delivered");
    }
}

#[tokio::test]
async fn silent_run_settles_as_nothing_to_do_without_notification_or_unread_dot() {
    let quoted = "The flag \"[SILENT]\" was checked and found 3 errors";
    for (reply, silent) in [("[SILENT]", true), ("nothing_to_do", true), (quoted, false)] {
        let (_dir, host, fake) = open_host(false).await;
        let thread = start_user_thread(&host, "silent").await;
        assert!(!unread(&host, &thread), "a fresh thread starts read");
        let svc = host.scheduled_tasks();
        let created = svc
            .create_task(request(
                StoredSchedule::Interval {
                    every_ms: HOUR as u64,
                },
                Some(thread.as_str()),
            ))
            .unwrap();
        svc.run_now(&host, &created.scheduled_task_id, None)
            .await
            .unwrap();
        wait_turn(&fake, &thread).await;
        assert!(fake.finish_turn(&thread, reply));
        let view = wait_settled(svc, &created.scheduled_task_id).await;
        let last = view.last_run.clone().unwrap();

        assert_eq!(view.last_run_status, LastRunStatus::Succeeded, "{reply:?}");
        assert_eq!(last.status, "completed", "{reply:?}");
        assert_eq!(last.error, None, "{reply:?}");
        if silent {
            assert_eq!(
                notified_texts(&host, &thread),
                Vec::<String>::new(),
                "{reply:?}"
            );
            assert_eq!(last.nothing_to_do, Some(true), "{reply:?}");
            assert_eq!(last.notification_suppressed, Some(true), "{reply:?}");
            assert!(
                !unread(&host, &thread),
                "{reply:?}: no blue dot for a silent run"
            );
        } else {
            assert_eq!(notified_texts(&host, &thread), vec![reply.to_owned()]);
            assert_eq!(last.nothing_to_do, None);
            assert_eq!(last.notification_suppressed, Some(false));
            assert!(
                unread(&host, &thread),
                "a spoken run leaves the thread unread"
            );
        }
        host.shutdown().await;
    }
}

#[tokio::test]
async fn silent_run_keeps_news_that_arrived_before_it_unread() {
    let (_dir, host, fake) = open_host(false).await;
    let thread = start_user_thread(&host, "prior-news").await;
    let svc = host.scheduled_tasks();
    let created = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: HOUR as u64,
            },
            Some(thread.as_str()),
        ))
        .unwrap();
    // A first, spoken run leaves the thread unread; the person has not looked yet.
    svc.run_now(&host, &created.scheduled_task_id, None)
        .await
        .unwrap();
    wait_turn(&fake, &thread).await;
    assert!(fake.finish_turn(&thread, "Disk is 91% full"));
    wait_settled(svc, &created.scheduled_task_id).await;
    assert!(unread(&host, &thread));
    // A later silent run must not mark that earlier news read.
    let second = svc
        .run_now(&host, &created.scheduled_task_id, None)
        .await
        .unwrap();
    wait_turn(&fake, &thread).await;
    assert!(fake.finish_turn(&thread, "[SILENT]"));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let view = svc
            .get_task_view(&created.scheduled_task_id)
            .unwrap()
            .unwrap();
        let last = view.last_run.unwrap();
        if last.firing_id == second.firing_id && last.status != "running" {
            assert_eq!(last.nothing_to_do, Some(true));
            break;
        }
        assert!(Instant::now() < deadline, "second run did not settle");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(unread(&host, &thread), "earlier news stays unread");
    host.shutdown().await;
}

#[tokio::test]
async fn silent_run_on_a_bot_thread_posts_nothing_in_the_bot_chat() {
    let (_dir, host, fake) = open_host(false).await;
    let reply = host
        .command(ClientFrame::CreateBot {
            req_id: "req-silent-bot".into(),
            client_request_id: "cid-silent-bot".into(),
            name: "Routine Bot".into(),
            purpose: "Runs routines".into(),
            face: goat2_contracts::BotFace {
                shape: "circle".into(),
                color: "#225588".into(),
                goat: false,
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
    let bot = host.bot(&reply.bot_id.unwrap()).unwrap();
    let thread = bot.session_thread_id.clone();
    let svc = host.scheduled_tasks();
    let created = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: HOUR as u64,
            },
            Some(thread.as_str()),
        ))
        .unwrap();
    svc.run_now(&host, &created.scheduled_task_id, None)
        .await
        .unwrap();
    wait_turn(&fake, &thread).await;
    assert!(fake.finish_turn(&thread, "[SILENT]"));
    let view = wait_settled(svc, &created.scheduled_task_id).await;
    assert_eq!(
        notified_texts(&host, &thread),
        Vec::<String>::new(),
        "the bot chat gets no line for a silent routine run"
    );
    assert_eq!(view.last_run.unwrap().nothing_to_do, Some(true));
    host.shutdown().await;
}

async fn wait_for_line(
    host: &Host,
    thread: &ThreadId,
    what: &str,
    hit: impl Fn(&LogEvent) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let lines = host.inner.store.read_after(thread, 0).unwrap();
        if lines.iter().any(|line| hit(&line.event)) {
            return;
        }
        assert!(Instant::now() < deadline, "{what} never reached the log");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn create_bot_thread(host: &Host, key: &str) -> ThreadId {
    let reply = host
        .command(ClientFrame::CreateBot {
            req_id: format!("req-{key}"),
            client_request_id: format!("cid-{key}"),
            name: "Routine Bot".into(),
            purpose: "Runs routines".into(),
            face: goat2_contracts::BotFace {
                shape: "circle".into(),
                color: "#225588".into(),
                goat: false,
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
        model_override: None,
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_person_message_to_a_bot_keeps_its_answer_even_when_it_reads_like_a_marker() {
    let (_dir, host, fake) = open_host(false).await;
    let thread = create_bot_thread(&host, "direct-bot").await;

    // Direct: the person's own message answered with a marker still gets that answer.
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
        |e| matches!(e, LogEvent::UserNotified(n) if n.text == "nothing_to_do"),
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
    svc.run_now(&host, &created.scheduled_task_id, None)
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
    wait_for_line(
        &host,
        &thread,
        "the mixed run's answer",
        |e| matches!(e, LogEvent::UserNotified(n) if n.text == "[SILENT]"),
    )
    .await;
    host.shutdown().await;
}

#[tokio::test]
async fn a_silent_run_never_marks_news_someone_else_wrote_during_it() {
    let (_dir, host, fake) = open_host(false).await;
    let thread = start_user_thread(&host, "foreign").await;
    let svc = host.scheduled_tasks();
    let created = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: HOUR as u64,
            },
            Some(thread.as_str()),
        ))
        .unwrap();
    svc.run_now(&host, &created.scheduled_task_id, None)
        .await
        .unwrap();
    wait_turn(&fake, &thread).await;
    // Someone else's news lands between the firing's input and its reply.
    host.append(
        &thread,
        vec![LogEvent::UserNotified(UserNotified {
            routine_missed: None,
            stall: None,
            run_id: None,
            kind: NotifyKind::Result,
            text: "Deploy finished".into(),
            source: None,
        })],
    )
    .unwrap();
    assert!(fake.finish_turn(&thread, "[SILENT]"));
    let view = wait_settled(svc, &created.scheduled_task_id).await;
    assert_eq!(view.last_run.unwrap().nothing_to_do, Some(true));
    assert_eq!(
        notified_texts(&host, &thread),
        vec!["Deploy finished".to_owned()]
    );
    assert!(unread(&host, &thread), "the other news stays unread");
    host.shutdown().await;
}

// ② failure backoff ------------------------------------------------------------------------

#[tokio::test]
async fn failed_automatic_runs_back_off_from_2m_doubling_to_a_2h_cap_and_reset_on_success() {
    let (_dir, host, _fake) = open_host(true).await;
    let real_thread = start_user_thread(&host, "backoff").await;
    let t0 = utc(2026, 12, 1, 0, 0);
    let (now, clock) = clock_at(t0);
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();
    let id = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: DAY as u64,
            },
            Some(MISSING_THREAD),
        ))
        .unwrap()
        .scheduled_task_id;
    let next = |svc: &ScheduledTaskService| svc.get_task(&id).unwrap().unwrap().next_run_at_ms;
    assert_eq!(next(&svc), Some(t0 + DAY));

    let mut at = t0 + DAY;
    for delay_min in [2, 4, 8, 16, 32, 64, 120, 120] {
        now.store(at, Ordering::SeqCst);
        assert_eq!(svc.fire_due_for_test(&host, at).await, 1, "due at {at}");
        let task = svc.get_task(&id).unwrap().unwrap();
        assert_eq!(task.last_run_status, LastRunStatus::Failed);
        assert_eq!(
            task.next_run_at_ms,
            Some(at + delay_min * MIN),
            "retry {delay_min} min after this failure"
        );
        // Nothing fires before the retry.
        assert_eq!(
            svc.fire_due_for_test(&host, at + delay_min * MIN - 1).await,
            0
        );
        at += delay_min * MIN;
    }

    // The target comes back: the retry succeeds and the next run is the regular one.
    svc.update_task(UpdateTaskRequest {
        id: id.clone(),
        bound_thread_id: Some(Some(real_thread.as_str().to_owned())),
        ..Default::default()
    })
    .unwrap();
    now.store(at, Ordering::SeqCst);
    assert_eq!(svc.fire_due_for_test(&host, at).await, 1);
    let view = wait_settled(&svc, &id).await;
    assert_eq!(view.last_run_status, LastRunStatus::Succeeded);
    assert_eq!(
        next(&svc),
        Some(at + DAY),
        "success keeps the regular cadence"
    );

    // The count restarted: the next failure waits 2 minutes again.
    svc.update_task(UpdateTaskRequest {
        id: id.clone(),
        bound_thread_id: Some(Some(MISSING_THREAD.to_owned())),
        ..Default::default()
    })
    .unwrap();
    at += DAY;
    now.store(at, Ordering::SeqCst);
    assert_eq!(svc.fire_due_for_test(&host, at).await, 1);
    assert_eq!(next(&svc), Some(at + 2 * MIN));
    host.shutdown().await;
}

#[tokio::test]
async fn backoff_never_waits_past_the_next_regular_run() {
    let (_dir, host, _fake) = open_host(true).await;
    let t0 = utc(2026, 12, 1, 0, 0);
    let (now, clock) = clock_at(t0);
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();
    let id = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: (5 * MIN) as u64,
            },
            Some(MISSING_THREAD),
        ))
        .unwrap()
        .scheduled_task_id;
    let mut at = t0 + 5 * MIN;
    for delay_min in [2, 4, 5, 5] {
        now.store(at, Ordering::SeqCst);
        assert_eq!(svc.fire_due_for_test(&host, at).await, 1);
        let next = svc.get_task(&id).unwrap().unwrap().next_run_at_ms;
        assert_eq!(next, Some(at + delay_min * MIN), "min(backoff, regular)");
        at += delay_min * MIN;
    }
    host.shutdown().await;
}

#[tokio::test]
async fn manual_failures_do_not_schedule_retries_and_retries_respect_active_hours() {
    let (_dir, host, _fake) = open_host(true).await;
    // 16:59Z, window 09:00-17:00 UTC: a 2-minute retry would land at 17:01, outside.
    let t0 = utc(2026, 12, 1, 16, 59);
    let (now, clock) = clock_at(t0 - DAY);
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();
    let id = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: DAY as u64,
            },
            Some(MISSING_THREAD),
        ))
        .unwrap()
        .scheduled_task_id;
    svc.set_task_timing(&id, None, window("09:00", "17:00", Some("UTC"), true))
        .unwrap();
    assert_eq!(svc.get_task(&id).unwrap().unwrap().next_run_at_ms, Some(t0));

    // A manual run that fails leaves the regular schedule alone.
    assert!(svc.run_now(&host, &id, None).await.is_err());
    assert_eq!(svc.get_task(&id).unwrap().unwrap().next_run_at_ms, Some(t0));

    now.store(t0, Ordering::SeqCst);
    assert_eq!(svc.fire_due_for_test(&host, t0).await, 1);
    assert_eq!(
        svc.get_task(&id).unwrap().unwrap().next_run_at_ms,
        Some(utc(2026, 12, 2, 9, 0)),
        "the retry waits for the window to open"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_failed_run_retries_with_backoff_unless_its_schedule_or_timing_changed_meanwhile() {
    let (_dir, host, fake) = open_host(false).await;
    let thread = start_user_thread(&host, "stale-retry").await;
    let t0 = utc(2026, 12, 1, 0, 0);
    let (now, clock) = clock_at(t0);
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();
    let id = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: DAY as u64,
            },
            Some(thread.as_str()),
        ))
        .unwrap()
        .scheduled_task_id;
    let next = |svc: &ScheduledTaskService| svc.get_task(&id).unwrap().unwrap().next_run_at_ms;
    let fire_and_wait_turn = |at: i64| {
        now.store(at, Ordering::SeqCst);
        let (svc, host, fake, thread) = (&svc, &host, &fake, &thread);
        async move {
            assert_eq!(svc.fire_due_for_test(host, at).await, 1);
            wait_turn(fake, thread).await;
        }
    };

    // A run that fails while nothing changed retries after 2 minutes.
    let at = t0 + DAY;
    fire_and_wait_turn(at).await;
    assert!(fake.crash(&thread, "simulated failure"));
    assert_eq!(
        wait_settled(&svc, &id).await.last_run_status,
        LastRunStatus::Failed
    );
    assert_eq!(next(&svc), Some(at + 2 * MIN));

    // The schedule changes while the retry runs: its failure keeps the new schedule's next run.
    let at = at + 2 * MIN;
    fire_and_wait_turn(at).await;
    svc.update_task(UpdateTaskRequest {
        id: id.clone(),
        schedule: Some(StoredSchedule::Interval {
            every_ms: (2 * DAY) as u64,
        }),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(next(&svc), Some(at + 2 * DAY));
    assert!(fake.crash(&thread, "simulated failure"));
    assert_eq!(
        wait_settled(&svc, &id).await.last_run_status,
        LastRunStatus::Failed
    );
    assert_eq!(
        next(&svc),
        Some(at + 2 * DAY),
        "update_task during the run wins"
    );

    // Same for a timing change.
    let at = at + 2 * DAY;
    fire_and_wait_turn(at).await;
    svc.set_task_timing(
        &id,
        None,
        StoredTiming {
            exact_timing: true,
            active_hours: None,
        },
    )
    .unwrap();
    assert_eq!(next(&svc), Some(at + 2 * DAY));
    assert!(fake.crash(&thread, "simulated failure"));
    assert_eq!(
        wait_settled(&svc, &id).await.last_run_status,
        LastRunStatus::Failed
    );
    assert_eq!(
        next(&svc),
        Some(at + 2 * DAY),
        "set_task_timing during the run wins"
    );
    host.shutdown().await;
}

// ③ top-of-hour stagger --------------------------------------------------------------------

#[test]
fn top_of_hour_tasks_get_a_deterministic_stagger_and_exact_timing_opts_out() {
    // Pinned from `printf sched_fixed | sha256sum`: first 8 bytes big-endian mod 300000.
    assert_eq!(stagger_offset_ms("sched_fixed"), 26_836);
    assert_eq!(stagger_offset_ms("sched_window"), 128_632);
    let spread: HashSet<i64> = (0..40)
        .map(|i| stagger_offset_ms(&format!("sched_{i}")))
        .collect();
    assert!(spread.len() >= 35, "ids spread over the window: {spread:?}");
    assert!(spread.iter().all(|s| (0..STAGGER_WINDOW_MS).contains(s)));

    let nine = fixed("09:00");
    let probe = utc(2026, 12, 1, 0, 0);
    let slot = compute_next_run_ms(&nine, probe).unwrap();
    let (_now, clock) = clock_at(slot - 3 * HOUR);
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();
    let task = svc.create_task(request(nine.clone(), None)).unwrap();
    let stagger = stagger_offset_ms(&task.scheduled_task_id);
    assert_eq!(
        svc.get_task(&task.scheduled_task_id)
            .unwrap()
            .unwrap()
            .next_run_at_ms,
        Some(slot + stagger)
    );

    let exact = StoredTiming {
        exact_timing: true,
        active_hours: None,
    };
    let view = svc
        .set_task_timing(&task.scheduled_task_id, None, exact.clone())
        .unwrap();
    assert_eq!(view.timing, Some(exact));
    assert_eq!(
        svc.get_task(&task.scheduled_task_id)
            .unwrap()
            .unwrap()
            .next_run_at_ms,
        Some(slot),
        "exactTiming fires on the minute"
    );

    // Off the hour, and interval schedules, are never staggered.
    let half = fixed("09:30");
    let half_task = svc.create_task(request(half.clone(), None)).unwrap();
    assert_eq!(
        svc.get_task(&half_task.scheduled_task_id)
            .unwrap()
            .unwrap()
            .next_run_at_ms,
        compute_next_run_ms(&half, slot - 3 * HOUR)
    );
    let every = StoredSchedule::Interval {
        every_ms: HOUR as u64,
    };
    assert_eq!(
        compute_next_run_for("sched_fixed", &every, &StoredTiming::default(), probe),
        Some(probe + HOUR)
    );

    // Between the slot and its staggered time, today's firing is still ahead.
    assert_eq!(
        compute_next_run_for("sched_fixed", &nine, &StoredTiming::default(), slot + 1),
        Some(slot + 26_836)
    );
}

#[test]
fn the_ticker_fires_at_the_staggered_time_and_staggers_the_next_slot_too() {
    let nine = fixed("09:00");
    let slot = compute_next_run_ms(&nine, utc(2026, 12, 1, 0, 0)).unwrap();
    let following = compute_next_run_ms(&nine, slot).unwrap();
    let mut store = ScheduleStore::open_in_memory().unwrap();
    let (_now, clock) = clock_at(slot - HOUR);
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();
    let mut task = svc
        .get_task(
            &svc.create_task(request(nine, None))
                .unwrap()
                .scheduled_task_id,
        )
        .unwrap()
        .unwrap();
    task.id = "sched_fixed".to_owned();
    task.next_run_at_ms = Some(slot + 26_836);
    store.insert_task(&task).unwrap();

    assert!(
        store.claim_due_tasks(slot).unwrap().is_empty(),
        "no :00 herd"
    );
    assert!(store.claim_due_tasks(slot + 26_835).unwrap().is_empty());
    let claimed = store.claim_due_tasks(slot + 26_836).unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].next_run_at_ms, Some(following + 26_836));
}

// ④ activeHours ----------------------------------------------------------------------------

#[test]
fn active_hours_defer_automatic_firings_to_the_next_window_opening() {
    let hourly = StoredSchedule::Interval {
        every_ms: HOUR as u64,
    };
    let day = window("09:00", "17:00", Some("UTC"), true);
    let next = |timing: &StoredTiming, now: i64| {
        compute_next_run_for("sched_window", &hourly, timing, now)
    };

    assert_eq!(
        next(&day, utc(2026, 12, 1, 10, 0)),
        Some(utc(2026, 12, 1, 11, 0))
    );
    assert_eq!(
        next(&day, utc(2026, 12, 1, 15, 59)),
        Some(utc(2026, 12, 1, 16, 59))
    );
    // The end is exclusive.
    assert_eq!(
        next(&day, utc(2026, 12, 1, 16, 0)),
        Some(utc(2026, 12, 2, 9, 0))
    );
    assert_eq!(
        next(&day, utc(2026, 12, 1, 16, 30)),
        Some(utc(2026, 12, 2, 9, 0))
    );
    // Before the window opens the same day.
    assert_eq!(
        next(&day, utc(2026, 12, 1, 2, 0)),
        Some(utc(2026, 12, 1, 9, 0))
    );

    // A window across midnight.
    let night = window("22:00", "06:00", Some("UTC"), true);
    assert_eq!(
        next(&night, utc(2026, 12, 1, 5, 30)),
        Some(utc(2026, 12, 1, 22, 0))
    );
    assert_eq!(
        next(&night, utc(2026, 12, 1, 23, 0)),
        Some(utc(2026, 12, 2, 0, 0))
    );

    // A fixed offset: 09:00-18:00 at +09:00 is 00:00-09:00 UTC.
    let kst = window("09:00", "18:00", Some("+09:00"), true);
    assert_eq!(
        next(&kst, utc(2026, 12, 1, 10, 0)),
        Some(utc(2026, 12, 2, 0, 0))
    );
    assert_eq!(
        next(&kst, utc(2026, 12, 1, 1, 0)),
        Some(utc(2026, 12, 1, 2, 0))
    );

    // Without exactTiming an on-the-hour opening is staggered like a fixed-time slot.
    let staggered = window("09:00", "17:00", Some("UTC"), false);
    assert_eq!(
        next(&staggered, utc(2026, 12, 1, 16, 30)),
        Some(utc(2026, 12, 2, 9, 0) + 128_632)
    );
}

#[tokio::test]
async fn the_ticker_waits_for_the_window_and_manual_runs_do_not() {
    let (_dir, host, _fake) = open_host(true).await;
    let thread = start_user_thread(&host, "window").await;
    let t0 = utc(2026, 12, 1, 20, 0);
    let (now, clock) = clock_at(t0);
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();
    let id = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: HOUR as u64,
            },
            Some(thread.as_str()),
        ))
        .unwrap()
        .scheduled_task_id;
    let view = svc
        .set_task_timing(&id, None, window("09:00", "17:00", Some("UTC"), true))
        .unwrap();
    let opening = utc(2026, 12, 2, 9, 0);
    assert_eq!(
        view.next_run_at.as_deref(),
        Some("2026-12-02T09:00:00.000Z")
    );

    // Nothing fires through the night.
    for hour in 1..13 {
        let at = t0 + hour * HOUR;
        now.store(at, Ordering::SeqCst);
        assert_eq!(
            svc.fire_due_for_test(&host, at).await,
            0,
            "{hour}h after 20:00"
        );
    }
    // A manual run outside the window starts now and leaves the schedule alone.
    let manual = svc.run_now(&host, &id, None).await.unwrap();
    assert_eq!(manual.dispatch_status, "accepted");
    wait_settled(&svc, &id).await;
    assert_eq!(
        svc.get_task(&id).unwrap().unwrap().next_run_at_ms,
        Some(opening)
    );

    // The window opens: it fires, and the next run stays inside the window.
    now.store(opening, Ordering::SeqCst);
    assert_eq!(svc.fire_due_for_test(&host, opening).await, 1);
    assert_eq!(
        svc.get_task(&id).unwrap().unwrap().next_run_at_ms,
        Some(opening + HOUR)
    );
    host.shutdown().await;
}

#[test]
fn timing_validation_refuses_bad_windows() {
    let (_now, clock) = clock_at(utc(2026, 12, 1, 0, 0));
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();
    let id = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: HOUR as u64,
            },
            None,
        ))
        .unwrap()
        .scheduled_task_id;
    for bad in [
        window("09:00", "09:00", None, false),
        window("9:00", "17:00", None, false),
        window("09:00", "24:00", None, false),
        window("09:00", "17:00", Some("Asia/Seoul"), false),
        window("09:00", "17:00", Some("+9"), false),
    ] {
        assert!(
            matches!(
                svc.set_task_timing(&id, None, bad.clone()),
                Err(ScheduleError::InvalidRequest(_))
            ),
            "{bad:?} must be refused"
        );
    }
    assert!(matches!(
        svc.set_task_timing(&id, Some("other-project"), StoredTiming::default()),
        Err(ScheduleError::PermissionDenied(_))
    ));
    let normalized = svc
        .set_task_timing(&id, None, window("09:00", "17:30", Some(" local "), false))
        .unwrap();
    assert_eq!(
        normalized
            .timing
            .unwrap()
            .active_hours
            .unwrap()
            .timezone
            .as_deref(),
        Some("local")
    );
}

#[test]
fn rows_and_json_from_before_timing_and_nothing_to_do_still_read() {
    let empty: StoredTiming = serde_json::from_str("{}").unwrap();
    assert_eq!(empty, StoredTiming::default());
    assert_eq!(serde_json::to_value(&empty).unwrap(), serde_json::json!({}));
    let full: StoredTiming = serde_json::from_str(
        r#"{"exactTiming":true,"activeHours":{"start":"09:00","end":"17:00"}}"#,
    )
    .unwrap();
    assert!(full.exact_timing);
    assert_eq!(full.active_hours.unwrap().timezone, None);

    let legacy_run: LastRunRecord = serde_json::from_value(serde_json::json!({
        "firingId": "fire_1", "runId": null, "threadId": null, "status": "completed",
        "dispatchStatus": "accepted", "requestedAt": "2026-12-01T09:00:00.000Z", "error": null
    }))
    .unwrap();
    assert_eq!(legacy_run.nothing_to_do, None);
    assert!(
        serde_json::to_value(&legacy_run)
            .unwrap()
            .get("nothingToDo")
            .is_none()
    );

    // A database made before timing_json existed opens, reads default timing, and stores new.
    let dir = tempfile::tempdir().unwrap();
    {
        let conn =
            rusqlite::Connection::open(dir.path().join(super::SCHEDULED_TASKS_DB_FILE)).unwrap();
        conn.execute_batch(
            "CREATE TABLE scheduled_tasks (
                id TEXT PRIMARY KEY, project_id TEXT NOT NULL, title TEXT NOT NULL,
                prompt TEXT NOT NULL, enabled INTEGER NOT NULL, bound_thread_id TEXT,
                fresh_session INTEGER NOT NULL DEFAULT 0, schedule_json TEXT NOT NULL,
                notification_policy TEXT NOT NULL, next_run_at_ms INTEGER,
                last_run_status TEXT NOT NULL, last_run_json TEXT, recent_runs_json TEXT NOT NULL,
                last_run_error TEXT, run_count INTEGER NOT NULL DEFAULT 0, last_run_at_ms INTEGER,
                webhook_token TEXT, webhook_secret_digest TEXT, webhook_signature_secret_ref TEXT,
                creator_model_selection_json TEXT, creator_runtime_mode TEXT, creator_cwd TEXT,
                created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL
            );
            INSERT INTO scheduled_tasks (id, project_id, title, prompt, enabled, schedule_json,
                notification_policy, next_run_at_ms, last_run_status, recent_runs_json,
                created_at_ms, updated_at_ms)
            VALUES ('sched_old', 'default', 'Old', 'Ping', 1,
                '{\"type\":\"interval\",\"everyMs\":3600000}', 'all_runs', 5, 'never', '[]', 1, 1);",
        )
        .unwrap();
    }
    let mut store = ScheduleStore::open(dir.path()).unwrap();
    let mut old = store.get_task("sched_old").unwrap().unwrap();
    assert_eq!(old.timing, StoredTiming::default());
    assert_eq!(old.to_view().timing, None);
    old.timing = window("09:00", "17:00", Some("UTC"), true);
    store.update_task(&old).unwrap();
    drop(store);
    let store = ScheduleStore::open(dir.path()).unwrap();
    assert_eq!(
        store.get_task("sched_old").unwrap().unwrap().timing,
        window("09:00", "17:00", Some("UTC"), true)
    );
}
