//! Deterministic simulations (fake `ScheduleClock`) for routine quiet endings, failure backoff,
//! the top-of-hour stagger and `activeHours` (W3-Routines S3a).

use crate::runner::ServiceRunnerTestExt as _;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use chrono::{TimeZone, Utc};
use goat2_contracts::{
    ClientFrame, InputId, InputMode, LogEvent, ModelSelection, NotifyKind, RuntimeMode, ThreadId,
    ThreadKind, UserNotified,
};

use goat2_host_kit::push::sign::PushKind;
use goat2_host_ports::push::doorbell::Doorbell;
use tokio::sync::broadcast;

use crate::api::{ThreadLive, WsHost};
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
        ..Default::default()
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
        )
        .with_scheduler_runner(Arc::new(crate::SchedulerDispatch)),
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (dir, host, fake)
}

async fn start_user_thread(host: &Host, key: &str) -> ThreadId {
    host.command(ClientFrame::StartThread {
        additional_workspace_roots: None,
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
    host.store()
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
    crate::bot::attention::serve(host, host.store().card(thread).unwrap()).unread
}

// ① [SILENT] / nothing_to_do ------------------------------------------------------------------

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
            runtime_mode: None,
            final_confirm: None,
            machine: None,
            req_id: "req-silent-bot".into(),
            client_request_id: "cid-silent-bot".into(),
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
    let first = wait_settled(svc, &created.scheduled_task_id).await;
    assert_eq!(first.last_run.unwrap().nothing_to_do, Some(true));
    svc.run_now(&host, &created.scheduled_task_id, None)
        .await
        .unwrap();
    wait_turn(&fake, &thread).await;
    assert!(fake.finish_turn(&thread, "`HEARTBEAT_OK`"));
    let view = wait_settled(svc, &created.scheduled_task_id).await;
    assert_eq!(
        notified_texts(&host, &thread),
        Vec::<String>::new(),
        "the bot chat gets no line for a silent routine run"
    );
    assert_eq!(view.last_run.unwrap().nothing_to_do, Some(true));
    host.shutdown().await;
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

/// The scheduled firing inputs still waiting in the thread's queue.
fn queued_firings(host: &Host, thread: &ThreadId) -> usize {
    let ids: HashSet<_> = (host.store().read_after(thread, 0).unwrap().into_iter())
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(i) if super::is_scheduled_firing_id(&i.client_request_id) => {
                Some(i.input_id)
            }
            _ => None,
        })
        .collect();
    let fold = host.store().fold(thread).unwrap();
    fold.queued_inputs
        .iter()
        .filter(|q| ids.contains(&q.input_id))
        .count()
}

/// Waits until `live` (watched before the input could run) brings the stored delivery of `input`.
/// The engine shows a turn before its inputs leave the queue, so [wait_turn] is too early for that.
async fn wait_delivered(mut live: broadcast::Receiver<ThreadLive>, input: &InputId) {
    let delivered = async {
        loop {
            if let ThreadLive::Line(line) = live.recv().await.expect("the thread's live lines")
                && matches!(&line.event, LogEvent::InputDelivered(d) if &d.input_id == input)
            {
                return;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), delivered)
        .await
        .expect("the input was not delivered");
}

#[tokio::test]
async fn a_task_deleted_after_the_ticker_claimed_it_never_fires() {
    let (_dir, host, fake) = open_host(false).await;
    let thread = start_user_thread(&host, "claimed-routine").await;
    person_says(&host, &thread, "work", "Work on it", InputMode::Followup).await;
    wait_turn(&fake, &thread).await;
    let svc = host.scheduled_tasks();
    let created = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: HOUR as u64,
            },
            Some(thread.as_str()),
        ))
        .unwrap();
    // The ticker claimed the task; the delete and its purge run before that dispatch takes the
    // task's guard.
    let claimed = svc.task_record_for_test(&created.scheduled_task_id);
    host.command(ClientFrame::DeleteScheduledTask {
        req_id: "req-delete-claimed".into(),
        client_request_id: "cid-delete-claimed".into(),
        scheduled_task_id: created.scheduled_task_id.clone(),
        machine: None,
    })
    .await
    .unwrap();
    let dispatched = svc.dispatch_claimed_for_test(&host, claimed).await;
    assert!(
        matches!(dispatched, Err(ScheduleError::NotFound(_))),
        "{dispatched:?}"
    );
    assert_eq!(
        queued_firings(&host, &thread),
        0,
        "no wake of a deleted task"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn cancelling_a_queued_automatic_firing_is_silent_and_keeps_regular_cadence() {
    let (_dir, host, fake) = open_host(false).await;
    let thread = start_user_thread(&host, "cancel-auto").await;
    person_says(&host, &thread, "work", "Work on it", InputMode::Followup).await;
    wait_turn(&fake, &thread).await;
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
    let at = t0 + DAY;
    now.store(at, Ordering::SeqCst);
    assert_eq!(svc.fire_due_for_test(&host, at).await, 1);
    assert_eq!(queued_firings(&host, &thread), 1);
    let input_id = host.store().fold(&thread).unwrap().queued_inputs[0]
        .input_id
        .clone();
    host.command(ClientFrame::CancelQueued {
        req_id: "cancel-auto".into(),
        client_request_id: "cancel-auto".into(),
        machine: None,
        thread_id: thread.clone(),
        input_id,
        expected_queue_revision: None,
    })
    .await
    .unwrap();
    let view = wait_settled(&svc, &id).await;
    let last = view.last_run.unwrap();
    assert_eq!(view.last_run_status, LastRunStatus::Failed);
    assert_eq!(last.error.as_deref(), Some("scheduled input was cancelled"));
    assert_eq!(
        (
            notified_texts(&host, &thread),
            last.notification_suppressed,
            svc.get_task(&id).unwrap().unwrap().next_run_at_ms
        ),
        (vec![], Some(true), Some(at + DAY))
    );
    assert_eq!(svc.fire_due_for_test(&host, at + 2 * MIN).await, 0);
    host.shutdown().await;
}

#[tokio::test]
async fn deleting_a_schedule_cancels_its_wake_still_waiting_in_the_queue() {
    let (_dir, host, fake) = open_host(false).await;
    let thread = start_user_thread(&host, "ghost-routine").await;
    person_says(&host, &thread, "work", "Work on it", InputMode::Followup).await;
    wait_turn(&fake, &thread).await;
    let svc = host.scheduled_tasks();
    let created = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: HOUR as u64,
            },
            Some(thread.as_str()),
        ))
        .unwrap();
    let other = svc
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
    svc.run_now(&host, &other.scheduled_task_id, None)
        .await
        .unwrap();
    assert_eq!(queued_firings(&host, &thread), 2);
    host.command(ClientFrame::DeleteScheduledTask {
        req_id: "req-delete".into(),
        client_request_id: "cid-delete".into(),
        scheduled_task_id: created.scheduled_task_id.clone(),
        machine: None,
    })
    .await
    .unwrap();
    assert_eq!(
        queued_firings(&host, &thread),
        1,
        "only the deleted task's wake left the queue"
    );
    // The other task's wake still runs once the turn ends.
    let wake = host.store().fold(&thread).unwrap().queued_inputs[0]
        .input_id
        .clone();
    let (live, _) = host.watch(&thread);
    assert!(fake.finish_turn(&thread, "done"));
    wait_delivered(live, &wake).await;
    assert_eq!(queued_firings(&host, &thread), 0);
    assert!(fake.finish_turn(&thread, "done"));
    wait_settled(svc, &other.scheduled_task_id).await;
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
            work: None,
            stall: None,
            webhook: None,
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

#[tokio::test]
async fn a_routine_that_cannot_start_after_a_restart_cut_it_off_rings_once() {
    let (_dir, host, fake) = open_host(false).await;
    let thread = start_user_thread(&host, "gate-breaks").await;
    let rings = Arc::new(std::sync::Mutex::new(Vec::new()));
    assert!(
        host.set_doorbell(Doorbell::recording(rings.clone()))
            .is_ok()
    );
    let failures = || {
        let rings = rings.lock().unwrap();
        rings
            .iter()
            .filter(|kind| **kind == PushKind::TurnFailed)
            .count()
    };
    let t0 = utc(2026, 12, 1, 0, 0);
    let (now, clock) = clock_at(t0);
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();
    let schedule = StoredSchedule::Interval {
        every_ms: DAY as u64,
    };
    let id = svc
        .create_task(request(schedule, Some(thread.as_str())))
        .unwrap()
        .scheduled_task_id;
    let mut at = t0 + DAY;
    now.store(at, Ordering::SeqCst);
    assert_eq!(svc.fire_due_for_test(&host, at).await, 1);
    wait_turn(&fake, &thread).await;
    svc.store()
        .lock()
        .unwrap()
        .settle_stale_running(at)
        .unwrap();
    assert_eq!(failures(), 0, "the run that was cut off told nobody");

    svc.update_task(UpdateTaskRequest {
        id: id.clone(),
        gate_script: Some(Some("goat-no-such-command".to_owned())),
        ..Default::default()
    })
    .unwrap();
    for name in ["the first failure rings", "its retry does not"] {
        at = svc.get_task(&id).unwrap().unwrap().next_run_at_ms.unwrap();
        now.store(at, Ordering::SeqCst);
        assert_eq!(svc.fire_due_for_test(&host, at).await, 1);
        let last = svc.get_task(&id).unwrap().unwrap().last_run.unwrap();
        assert_eq!(last.dispatch_status, "gate_failed");
        assert_eq!(failures(), 1, "{name}");
    }
    host.shutdown().await;
}

#[tokio::test]
async fn a_team_routine_that_failed_halfway_rings_and_is_not_started_again() {
    let (_dir, host, _fake) = open_host(true).await;
    let thread = start_user_thread(&host, "team-halfway").await;
    let rings = Arc::new(std::sync::Mutex::new(Vec::new()));
    assert!(
        host.set_doorbell(Doorbell::recording(rings.clone()))
            .is_ok()
    );
    let t0 = utc(2026, 12, 1, 0, 0);
    let (now, clock) = clock_at(t0);
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();
    let schedule = StoredSchedule::Interval {
        every_ms: DAY as u64,
    };
    let mut create = request(schedule, Some(thread.as_str()));
    create.prompt = format!(
        "goat-team-routine/v1\n{}",
        serde_json::json!({
            "id": "halfway", "name": "Halfway",
            "schedule": { "type": "interval", "everyMs": DAY },
            "steps": [
                { "id": "first", "prompt": "Say hello" },
                { "id": "second", "prompt": "Never runs", "dependsOn": ["first"], "gateScript": "goat-no-such-command" },
            ],
        })
    );
    let id = svc.create_task(create).unwrap().scheduled_task_id;
    for day in 1..=2 {
        let at = t0 + day * DAY;
        now.store(at, Ordering::SeqCst);
        assert_eq!(svc.fire_due_for_test(&host, at).await, 1);
        let task = svc.get_task(&id).unwrap().unwrap();
        let error = task.last_run_error;
        assert_eq!(task.last_run_status, LastRunStatus::Failed, "{error:?}");
        let next = task.next_run_at_ms;
        assert_eq!(
            next,
            Some(at + DAY),
            "the finished step is not repeated early"
        );
        let rings = rings.lock().unwrap();
        let failures = rings.iter().filter(|kind| **kind == PushKind::TurnFailed);
        assert_eq!(
            failures.count(),
            usize::try_from(day).unwrap(),
            "each day is news"
        );
    }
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
        compute_next_run_for("sched_fixed", &every, &StoredTiming::default(), None, probe),
        Some(probe + HOUR)
    );

    // Between the slot and its staggered time, today's firing is still ahead.
    assert_eq!(
        compute_next_run_for(
            "sched_fixed",
            &nine,
            &StoredTiming::default(),
            None,
            slot + 1
        ),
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
        compute_next_run_for("sched_window", &hourly, timing, None, now)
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

#[tokio::test]
async fn ticker_loop_backs_off_on_claim_error_and_empty_due_claim_and_wakes_on_notify_or_shutdown()
{
    let (dir, host, _fake) = open_host(true).await;
    let thread = start_user_thread(&host, "ticker-backoff").await;
    let svc = host.scheduled_tasks();

    let created = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: HOUR as u64,
            },
            Some(thread.as_str()),
        ))
        .unwrap();
    let task_id = created.scheduled_task_id;
    let db_path = dir.path().join("scheduled-tasks.sqlite");

    // Part 1: claim_due_tasks SQLite error must back off instead of hot-spinning.
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE scheduled_tasks SET next_run_at_ms = ?1 WHERE id = ?2",
            rusqlite::params![now_ms - 1_000, &task_id],
        )
        .unwrap();
        conn.execute_batch(
            "CREATE TRIGGER fail_claim_test BEFORE UPDATE ON scheduled_tasks
             BEGIN
                 SELECT RAISE(ABORT, 'injected claim failure');
             END;",
        )
        .unwrap();
    }

    svc.reset_tick_claim_attempts_for_test();
    svc.poke();
    tokio::time::sleep(std::time::Duration::from_millis(160)).await;
    let error_attempts = svc.tick_claim_attempts_for_test();
    assert!(
        (1..=2).contains(&error_attempts),
        "ticker_loop must back off on claim_due_tasks error instead of hot-spinning, got {error_attempts} attempts in 160ms"
    );

    // Dropping the trigger and poking the ticker must wake immediately (not wait out full backoff)
    // and claim + advance the task.
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("DROP TRIGGER fail_claim_test;").unwrap();
    }
    let poke_start = std::time::Instant::now();
    svc.poke();
    let mut advanced = false;
    for _ in 0..50 {
        if let Some(task) = svc.get_task(&task_id).unwrap()
            && task
                .next_run_at_ms
                .is_some_and(|next| next > chrono::Utc::now().timestamp_millis())
        {
            advanced = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        advanced,
        "poking ticker after clearing error must advance due task"
    );
    assert!(
        poke_start.elapsed() < std::time::Duration::from_millis(500),
        "notify wakeup took too long: {:?}",
        poke_start.elapsed()
    );

    // Part 2: empty claim when next_ms <= now_ms (overdue beyond grace + pinned due timestamp)
    // must also back off instead of hot-spinning, and still wake immediately on shutdown.
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute(
            "UPDATE scheduled_tasks SET next_run_at_ms = 1 WHERE id = ?1",
            rusqlite::params![&task_id],
        )
        .unwrap();
        conn.execute_batch(
            "CREATE TRIGGER pin_overdue_test AFTER UPDATE ON scheduled_tasks
             WHEN NEW.next_run_at_ms > 1
             BEGIN
                 UPDATE scheduled_tasks SET next_run_at_ms = 1 WHERE id = NEW.id;
             END;",
        )
        .unwrap();
    }

    svc.reset_tick_claim_attempts_for_test();
    svc.poke();
    tokio::time::sleep(std::time::Duration::from_millis(160)).await;
    let empty_attempts = svc.tick_claim_attempts_for_test();
    assert!(
        (1..=2).contains(&empty_attempts),
        "ticker_loop must back off on empty due claim instead of hot-spinning, got {empty_attempts} attempts in 160ms"
    );

    let shutdown_start = std::time::Instant::now();
    host.shutdown().await;
    assert!(
        shutdown_start.elapsed() < std::time::Duration::from_millis(500),
        "shutdown during ticker backoff should wake immediately, took {:?}",
        shutdown_start.elapsed()
    );
}

#[tokio::test]
async fn hub_connector_freeze_leaves_bot_due_and_allows_unrelated_timers() {
    let (_dir, host, _fake) = open_host(true).await;
    let bot = host.bot(&goat2_contracts::BotId::new("goat")).unwrap();
    let user = start_user_thread(&host, "unrelated").await;
    let t0 = utc(2026, 12, 1, 0, 0);
    let (now, clock) = clock_at(t0);
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();
    let create = |id: &ThreadId| {
        svc.create_task(request(
            StoredSchedule::Interval {
                every_ms: HOUR as u64,
            },
            Some(id.as_str()),
        ))
        .unwrap()
        .scheduled_task_id
    };
    let bot_id = create(&bot.session_thread_id);
    let user_id = create(&user);
    let due = t0 + HOUR;
    now.store(due, Ordering::SeqCst);
    host.bot_admission()
        .freeze(&host.options().data_dir)
        .unwrap();
    assert_eq!(svc.fire_due_for_test(&host, due).await, 1);
    assert_eq!(
        svc.get_task(&bot_id).unwrap().unwrap().next_run_at_ms,
        Some(due)
    );
    assert_eq!(
        svc.get_task(&user_id).unwrap().unwrap().next_run_at_ms,
        Some(due + HOUR)
    );
    assert!(svc.run_now(&host, &bot_id, None).await.is_err());
    host.bot_admission().thaw(&host.options().data_dir).unwrap();
    assert_eq!(svc.fire_due_for_test(&host, due).await, 1);
    assert_eq!(svc.fire_due_for_test(&host, due).await, 0);
    host.shutdown().await;
}

fn due_bot_timer(host: &Host) -> (Arc<ScheduledTaskService>, ThreadId, String, i64) {
    let thread = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    let t0 = utc(2026, 12, 1, 0, 0);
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
    let due = t0 + HOUR;
    now.store(due, Ordering::SeqCst);
    (svc, thread, id, due)
}

#[tokio::test]
async fn bot_timer_contention_preserves_the_occurrence_until_one_dispatch() {
    let (_dir, host, fake) = open_host(true).await;
    let (svc, thread, id, due) = due_bot_timer(&host);
    let before = svc.task_record_for_test(&id);
    assert_eq!(before.next_run_at_ms, Some(due));

    // NoBots has no transfer service. Model an active writer holding the shared
    // gate while the ticker needs exclusive access to claim and seal.
    let gate = tokio::sync::RwLock::new(());
    let writer = gate.read().await;
    let mut attempts = 0;
    let mut try_claim = async || {
        svc.runner()
            .claim_due_with(&host, due, async |claim, release| {
                attempts += 1;
                let _exclusive = gate.try_write().map_err(|_| "Hub writes still active")?;
                host.bot_runtime()
                    .claim_bot_timers(&host, claim, release)
                    .await
            })
            .await
            .unwrap()
    };
    for _ in 0..2 {
        assert!(try_claim().await.is_empty());
        assert_eq!(svc.task_record_for_test(&id), before);
    }
    assert!(fake.turn_inputs(&thread).is_empty());
    drop(writer);

    let mut claimed = try_claim().await;
    assert_eq!(attempts, 3);
    assert_eq!(claimed.len(), 1);
    svc.dispatch_claimed_for_test(&host, claimed.pop().unwrap())
        .await
        .unwrap();
    assert_eq!(
        wait_settled(&svc, &id).await.last_run_status,
        LastRunStatus::Succeeded
    );
    assert_eq!(svc.fire_due_for_test(&host, due).await, 0);
    assert_eq!(svc.fire_due_for_test(&host, due + 2 * MIN).await, 0);
    let task = svc.task_record_for_test(&id);
    assert_eq!(task.next_run_at_ms, Some(due + HOUR));
    assert_eq!(task.run_count, 1);
    assert_eq!(fake.turn_inputs(&thread).len(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn bot_timer_rechecks_a_freeze_that_races_admission() {
    let (_dir, host, _fake) = open_host(true).await;
    let (svc, _thread, id, due) = due_bot_timer(&host);
    let before = svc.task_record_for_test(&id);
    let claimed = svc
        .runner()
        .claim_due_with(&host, due, async |claim, release| {
            let mut freeze_then_claim = || {
                // Freeze closes admission before reporting the live ticket.
                assert!(
                    host.bot_admission()
                        .freeze(&host.options().data_dir)
                        .is_err()
                );
                claim();
            };
            host.bot_runtime()
                .claim_bot_timers(&host, &mut freeze_then_claim, release)
                .await
        })
        .await
        .unwrap();
    assert!(host.bot_runtime().bot_writes_frozen(&host));
    assert!(claimed.is_empty());
    assert_eq!(svc.task_record_for_test(&id), before);
    host.bot_admission().thaw(&host.options().data_dir).unwrap();
    host.shutdown().await;
}

/// #6215: a claim the Hub could not seal fires nothing, but its occurrence must not be lost
/// either. The runtime releases it under the claim's admission: it is due again, the reason
/// shows on the routine, and the next sealed claim fires it exactly once.
#[tokio::test]
async fn unsealed_bot_timer_claim_stays_due_records_why_and_fires_once_later() {
    let (_dir, host, fake) = open_host(true).await;
    let (svc, thread, id, due) = due_bot_timer(&host);
    let claimed = svc
        .runner()
        .claim_due_with(&host, due, async |claim, release| {
            host.bot_runtime()
                .claim_bot_timers(&host, claim, &mut |_: &str| ())
                .await?;
            assert!(svc.store().try_lock().is_ok(), "store locked during seal");
            assert_eq!(
                svc.task_record_for_test(&id).next_run_at_ms,
                Some(due + HOUR),
                "the claim advanced the watermark before the seal"
            );
            // The Hub runtime calls release while it still holds the claim's admission.
            release("Hub acknowledgment lost");
            Err("Hub acknowledgment lost".into())
        })
        .await
        .unwrap();
    assert!(claimed.is_empty());
    let task = svc.task_record_for_test(&id);
    assert_eq!(task.next_run_at_ms, Some(due), "the occurrence stays due");
    assert_eq!(task.last_run_status, LastRunStatus::Failed);
    assert_eq!(task.run_count, 0);
    assert!(task.recent_runs.is_empty());
    let error = task
        .last_run_error
        .expect("the failure shows on the routine");
    assert!(error.contains("Hub acknowledgment lost"), "{error}");
    assert!(fake.turn_inputs(&thread).is_empty());

    // The next claim seals and fires the same occurrence once, clearing the error.
    assert_eq!(svc.fire_due_for_test(&host, due + 2 * MIN).await, 1);
    let task = wait_settled(&svc, &id).await;
    assert_eq!(task.last_run_status, LastRunStatus::Succeeded);
    assert_eq!(task.last_run_error, None);
    assert_eq!(fake.turn_inputs(&thread).len(), 1);
    assert_eq!(svc.fire_due_for_test(&host, due + 3 * MIN).await, 0);
    let task = svc.task_record_for_test(&id);
    assert_eq!(task.run_count, 1);
    assert_eq!(task.next_run_at_ms, Some(due + 2 * MIN + HOUR));
    host.shutdown().await;
}

/// A Hub that keeps refusing bot timer claims was asked on every 5 s tick, each time holding its
/// copy lock and exporting the whole Hub (devlog 2026-12-21-host-cpu-autohub-livelock). The ticker
/// now asks again after 15 s, 30 s, then every 60 s; plain timers keep firing in between, the bot
/// timer stays due, and a sealed claim restores the normal cadence.
#[tokio::test]
async fn refused_hub_timer_claims_back_off_while_plain_timers_keep_firing() {
    let (_dir, host, _fake) = open_host(true).await;
    let (svc, _thread, id, due) = due_bot_timer(&host);
    let plain = svc
        .create_task(request(
            StoredSchedule::Interval {
                every_ms: MIN as u64,
            },
            None,
        ))
        .unwrap()
        .scheduled_task_id;
    let mut asked = Vec::new();
    let mut plain_fired = Vec::new();
    for second in (0..=160).step_by(5) {
        let claimed = svc
            .runner()
            .claim_due_gated(
                &host,
                due + second * 1000,
                true,
                async |_claim, _release| {
                    asked.push(second);
                    Err("Hub copy in progress".to_owned())
                },
            )
            .await
            .unwrap();
        assert!(claimed.iter().all(|task| task.id == plain));
        if !claimed.is_empty() {
            plain_fired.push(second);
        }
    }
    assert_eq!(asked, [0, 15, 45, 105]);
    assert!(
        plain_fired.iter().any(|second| !asked.contains(second)),
        "plain timers fire while the Hub claim waits: {plain_fired:?}"
    );
    assert_eq!(svc.task_record_for_test(&id).next_run_at_ms, Some(due));
    // The wait ends at 165 s; that claim seals and the next one asks the Hub at once.
    let claimed = svc
        .runner()
        .claim_due_gated(&host, due + 165_000, true, async |claim, release| {
            host.bot_runtime()
                .claim_bot_timers(&host, claim, release)
                .await
        })
        .await
        .unwrap();
    assert!(
        claimed.iter().any(|task| task.id == id),
        "the bot timer fires"
    );
    assert_eq!(
        *svc.hub_claim_backoff().lock().unwrap(),
        goat2_host_ports::scheduled_tasks::guards::HubClaimBackoff::default()
    );
    host.shutdown().await;
}

/// A release never overrides what happened to the row after the claim: an edit or pause wins.
#[tokio::test]
async fn releasing_a_claim_leaves_a_routine_changed_since_the_claim_alone() {
    let (_dir, host, _fake) = open_host(true).await;
    let (svc, thread, id, due) = due_bot_timer(&host);
    let claimed = svc
        .runner()
        .claim_due_with(&host, due, async |claim, release| {
            host.bot_runtime()
                .claim_bot_timers(&host, claim, &mut |_: &str| ())
                .await?;
            assert_eq!(
                svc.pause_tasks_for_thread(thread.as_str()).unwrap(),
                std::slice::from_ref(&id)
            );
            release("Hub acknowledgment lost");
            Err("Hub acknowledgment lost".into())
        })
        .await
        .unwrap();
    assert!(claimed.is_empty());
    let task = svc.task_record_for_test(&id);
    assert!(!task.enabled);
    assert_eq!(task.last_run_error, None);
    host.shutdown().await;
}

#[tokio::test]
async fn team_partial_failure_does_not_retry_the_successful_step() {
    let (_dir, host, fake) = open_host(true).await;
    let tid = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    let t0 = utc(2026, 12, 1, 0, 0);
    let (now, clock) = clock_at(t0);
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();
    let mut req = request(
        StoredSchedule::Interval {
            every_ms: DAY as u64,
        },
        None,
    );
    req.creator_runtime_mode = Some(RuntimeMode::FullAccess);
    req.prompt = r#"goat-team-routine/v1
id = "partial"
name = "Partial"
[schedule]
type = "interval"
everyMs = 86400000
[[steps]]
id = "report"
prompt = "Send the report"
[[steps]]
id = "followup"
dependsOn = ["report"]
botId = "missing"
prompt = "Check delivery"
"#
    .into();
    let id = svc.create_task(req).unwrap().scheduled_task_id;
    let at = t0 + DAY;
    now.store(at, Ordering::SeqCst);
    assert_eq!(svc.fire_due_for_test(&host, at).await, 1);
    let task = svc.get_task(&id).unwrap().unwrap();
    assert_eq!(task.last_run_status, LastRunStatus::Failed);
    assert_eq!(task.last_run_error.as_deref(), Some("target bot not found"));
    assert_eq!(fake.turn_inputs(&tid).len(), 1);
    now.store(at + 2 * MIN, Ordering::SeqCst);
    let retries = svc.fire_due_for_test(&host, at + 2 * MIN).await;
    assert_eq!(
        (task.next_run_at_ms, retries, fake.turn_inputs(&tid).len()),
        (Some(at + DAY), 0, 1)
    );
    host.shutdown().await;
}

#[tokio::test]
async fn team_schedule_deletion_purges_only_its_queued_timed_out_step() {
    let (_dir, host, fake) = open_host(false).await;
    let tid = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    let svc = host.scheduled_tasks();
    let schedule = || {
        svc.create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Shared routine".into(),
            prompt: r#"goat-team-routine/v1
id = "shared"
name = "Shared"
[schedule]
type = "interval"
everyMs = 300000
[[steps]]
id = "report"
prompt = "Send report"
timeoutMs = 1000
"#
            .into(),
            schedule: StoredSchedule::Interval { every_ms: 300_000 },
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id
    };
    person_says(&host, &tid, "busy", "Stay busy", InputMode::Followup).await;
    wait_turn(&fake, &tid).await;
    let deleted = schedule();
    let kept = schedule();
    let (first, second) = tokio::join!(
        svc.run_now(&host, &deleted, None),
        svc.run_now(&host, &kept, None),
    );
    for result in [first, second] {
        let err = result.unwrap_err();
        assert!(err.to_string().contains("timed out"), "{err}");
    }
    let queued = || host.store().fold(&tid).unwrap().queued_inputs;
    let step_id = |id: &str| {
        let last = svc.get_task(id).unwrap().unwrap().last_run.unwrap();
        format!("team:shared:{}:report", last.firing_id)
    };
    let step_input = |step: &str| {
        svc.active_runs().lock().unwrap()[step]
            .input_id
            .clone()
            .unwrap()
    };
    let deleted_step = step_id(&deleted);
    let deleted_input = step_input(&deleted_step);
    let kept_input = step_input(&step_id(&kept));
    let before = queued();
    assert!(before.iter().any(|q| q.input_id == deleted_input));
    assert!(before.iter().any(|q| q.input_id == kept_input));
    host.command(ClientFrame::DeleteScheduledTask {
        req_id: "delete-team".into(),
        client_request_id: "delete-team".into(),
        scheduled_task_id: deleted,
        machine: None,
    })
    .await
    .unwrap();
    let after = queued();
    assert_eq!(after.len(), before.len() - 1);
    assert!(!after.iter().any(|q| q.input_id == deleted_input));
    assert!(after.iter().any(|q| q.input_id == kept_input));
    assert!(fake.active_turn(&tid).is_some());
    tokio::time::timeout(Duration::from_secs(10), async {
        while svc
            .active_runs()
            .lock()
            .unwrap()
            .contains_key(&deleted_step)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("cancellation released the timed-out step guard");
    host.shutdown().await;
}

// A start set while a claimed run is on its way (#7657) ----------------------------------------

#[tokio::test]
async fn a_claimed_run_does_not_start_before_a_start_set_since() {
    let (_dir, host, _fake) = open_host(true).await;
    let svc = host.scheduled_tasks();
    let hourly = StoredSchedule::Interval {
        every_ms: HOUR as u64,
    };
    let id = svc
        .create_task(request(hourly, None))
        .unwrap()
        .scheduled_task_id;
    let claimed = svc.get_task(&id).unwrap().unwrap();
    let now = svc.now_ms();
    let start_at = |start: i64| {
        svc.update_task(UpdateTaskRequest {
            id: id.clone(),
            starts_at_ms: Some(Some(start)),
            ..Default::default()
        })
        .unwrap();
        svc.get_task(&id).unwrap().unwrap()
    };
    // The first run on a fresh host waits for the provider list, and the start is moved meanwhile.
    let runner = svc.runner();
    let mut waiting = std::pin::pin!(runner.dispatch_task(&host, claimed.clone(), now));
    tokio::select! {
        biased;
        early = &mut waiting => panic!("the run did not wait: {early:?}"),
        () = std::future::ready(()) => {}
    }
    let moved = start_at(now + 24 * HOUR);
    for refused in [
        waiting.await,
        runner.dispatch_task(&host, claimed, now).await,
    ] {
        assert!(matches!(refused, Err(ScheduleError::PermissionDenied(_))));
    }
    assert_eq!(svc.get_task(&id).unwrap().unwrap().run_count, 0);
    // A run by hand from the terminal is claimed with that start on it, and runs.
    assert!(runner.dispatch_task(&host, moved, now).await.is_ok());
    host.shutdown().await;
}
