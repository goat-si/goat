use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use chrono::{Local, TimeZone};

use super::{check_window, parse_starts_at};
use crate::scheduled_tasks::{
    CreateTaskRequest, ScheduleError, ScheduleStore, ScheduledTaskService, StoredSchedule,
    StoredTiming, TaskRecord, UpdateTaskRequest, compute_next_run_for, compute_next_run_from,
};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

/// A wall-clock time on this machine, whose zone fixed times are in.
fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
    (Local.with_ymd_and_hms(year, month, day, hour, minute, 0))
        .earliest()
        .unwrap()
        .timestamp_millis()
}

/// Monday 28 December 2026, 10:00: the day "Monday, January 18, once" is asked for.
fn asked() -> i64 {
    at(2026, 12, 28, 10, 0)
}

fn mondays(time: &str) -> StoredSchedule {
    StoredSchedule::FixedTime {
        time_of_day: time.into(),
        weekdays: Some(vec![1]),
    }
}

fn hourly() -> StoredSchedule {
    StoredSchedule::Interval {
        every_ms: HOUR as u64,
    }
}

/// A service whose clock the test moves.
fn service(now_ms: i64) -> (Arc<ScheduledTaskService>, Arc<AtomicI64>) {
    let now = Arc::new(AtomicI64::new(now_ms));
    let clock = Arc::clone(&now);
    let svc = ScheduledTaskService::in_memory(Some(Arc::new(move || clock.load(Ordering::SeqCst))))
        .unwrap();
    (svc, now)
}

fn request(schedule: StoredSchedule, start: Option<i64>, end: Option<i64>) -> CreateTaskRequest {
    CreateTaskRequest {
        project_id: "p".into(),
        title: "t".into(),
        prompt: "Check it".into(),
        bound_thread_id: Some("thr-1".into()),
        schedule,
        starts_at_ms: start,
        expires_at_ms: end,
        ..Default::default()
    }
}

fn create(svc: &ScheduledTaskService, req: CreateTaskRequest) -> TaskRecord {
    let id = svc.create_task(req).unwrap().scheduled_task_id;
    stored(svc, &id)
}

fn stored(svc: &ScheduledTaskService, id: &str) -> TaskRecord {
    svc.get_task(id).unwrap().unwrap()
}

fn update(
    svc: &ScheduledTaskService,
    id: &str,
    change: UpdateTaskRequest,
) -> Result<TaskRecord, ScheduleError> {
    svc.update_task(UpdateTaskRequest {
        id: id.into(),
        ..change
    })?;
    Ok(stored(svc, id))
}

/// Every time the ticker claims a run, asked once an hour until `until_ms`.
fn runs_until(svc: &ScheduledTaskService, now: &AtomicI64, until_ms: i64) -> Vec<i64> {
    let mut runs = Vec::new();
    while now.load(Ordering::SeqCst) < until_ms {
        let at_ms = now.fetch_add(HOUR, Ordering::SeqCst) + HOUR;
        svc.expire_due().unwrap();
        let claimed = svc.store().lock().unwrap().claim_due_tasks(at_ms).unwrap();
        runs.extend(claimed.iter().map(|_| at_ms));
    }
    runs
}

#[test]
fn monday_january_18_once_skips_january_4_and_11() {
    let (svc, now) = service(asked());
    let task = create(
        &svc,
        request(
            mondays("09:30"),
            Some(at(2027, 1, 18, 0, 0)),
            Some(at(2027, 1, 19, 0, 0)),
        ),
    );
    assert_eq!(task.next_run_at_ms, Some(at(2027, 1, 18, 9, 30)));
    // The clock ticks on the hour, so the 09:30 run is claimed at 10:00.
    assert_eq!(
        runs_until(&svc, &now, at(2027, 2, 15, 0, 0)),
        [at(2027, 1, 18, 10, 0)]
    );
    let ended = stored(&svc, &task.id);
    assert!(!ended.enabled && ended.next_run_at_ms.is_none());
}

#[test]
fn a_run_due_exactly_at_the_start_counts() {
    let nine = at(2027, 1, 18, 9, 30);
    let next = |start| compute_next_run_from(&mondays("09:30"), Some(start), asked());
    assert_eq!(next(nine), Some(nine));
    assert_eq!(next(nine + 1), Some(at(2027, 1, 25, 9, 30)));
    // A start that is past, or none, leaves the nearest Monday.
    assert_eq!(next(asked() - DAY), Some(at(2027, 1, 4, 9, 30)));
    assert_eq!(
        compute_next_run_from(&mondays("09:30"), None, asked()),
        Some(at(2027, 1, 4, 9, 30))
    );
}

#[test]
fn the_stagger_never_brings_back_a_slot_before_the_start() {
    // "sched_fixed" is staggered by 26,836 ms, so its 09:00 slot fires at 09:00:26.836.
    let next = |start, now| {
        compute_next_run_for(
            "sched_fixed",
            &mondays("09:00"),
            &StoredTiming::default(),
            Some(start),
            now,
        )
    };
    let slot = at(2027, 1, 18, 9, 0);
    assert_eq!(next(slot, asked()), Some(slot + 26_836));
    let week_later = Some(at(2027, 1, 25, 9, 0) + 26_836);
    assert_eq!(next(slot + 1_000, asked()), week_later);
    assert_eq!(next(slot + 1_000, slot + 2_000), week_later);
}

#[test]
fn an_interval_begins_at_its_start() {
    let (svc, now) = service(asked());
    let start = asked() + 9 * DAY;
    let task = create(&svc, request(hourly(), Some(start), Some(start + 3 * HOUR)));
    assert_eq!(task.next_run_at_ms, Some(start));
    assert_eq!(
        runs_until(&svc, &now, start + DAY),
        [start, start + HOUR, start + 2 * HOUR]
    );
}

#[test]
fn a_start_can_be_moved_and_removed() {
    let (svc, now) = service(asked());
    let id = create(&svc, request(mondays("09:30"), None, None)).id;
    let start = |at| UpdateTaskRequest {
        starts_at_ms: Some(at),
        ..Default::default()
    };
    let next = |change| update(&svc, &id, change).unwrap().next_run_at_ms;
    assert_eq!(
        next(start(Some(at(2027, 1, 12, 0, 0)))),
        Some(at(2027, 1, 18, 9, 30))
    );
    // Left out, it stays: also through off and on again.
    for enabled in [false, true] {
        let change = UpdateTaskRequest {
            enabled: Some(enabled),
            ..Default::default()
        };
        let task = update(&svc, &id, change).unwrap();
        assert_eq!(task.starts_at_ms, Some(at(2027, 1, 12, 0, 0)));
        let due = enabled.then_some(at(2027, 1, 18, 9, 30));
        assert_eq!(task.next_run_at_ms, due);
    }
    assert_eq!(next(start(None)), Some(at(2027, 1, 4, 9, 30)));
    assert_eq!(stored(&svc, &id).starts_at_ms, None);

    // Neither setting nor removing a start that is past restarts an interval's count.
    let every = create(&svc, request(hourly(), None, None));
    now.fetch_add(HOUR / 2, Ordering::SeqCst);
    for past in [Some(asked() - DAY), None] {
        let task = update(&svc, &every.id, start(past)).unwrap();
        assert_eq!(task.next_run_at_ms, every.next_run_at_ms);
    }
}

#[test]
fn a_start_needs_time_before_the_end() {
    let (svc, _) = service(asked());
    let (start, end) = (asked() + DAY, asked() + 2 * DAY);
    assert!(check_window(Some(end - 1), Some(end)).is_ok());
    assert!(check_window(Some(end), None).is_ok() && check_window(None, Some(end)).is_ok());
    for late in [end, end + 1] {
        let refused = svc.create_task(request(hourly(), Some(late), Some(end)));
        assert!(matches!(refused, Err(ScheduleError::InvalidRequest(_))));
    }
    // Either side of a stored pair is checked against the other, also while the routine is off.
    let id = create(&svc, request(hourly(), Some(start), Some(end))).id;
    for enabled in [None, Some(false)] {
        for (starts_at_ms, expires_at_ms) in [(Some(Some(end)), None), (None, Some(Some(start)))] {
            let change = UpdateTaskRequest {
                enabled,
                starts_at_ms,
                expires_at_ms,
                ..Default::default()
            };
            let refused = update(&svc, &id, change);
            assert!(matches!(refused, Err(ScheduleError::InvalidRequest(_))));
        }
    }
    assert!(stored(&svc, &id).enabled);
}

#[test]
fn before_the_start_events_do_nothing_and_a_manual_run_works() {
    let (svc, _) = service(asked());
    let start = asked() + DAY;
    let task = create(&svc, request(hourly(), Some(start), None));
    assert!(!task.live_at(start - 1) && task.live_at(start));
    assert!(svc.load_manual_task(&task.id, None).is_ok());
}

#[test]
fn a_failed_run_is_not_tried_again_before_a_start_set_since() {
    use crate::scheduled_tasks::quiet_endings::apply_failure_backoff;
    use crate::scheduled_tasks::{LastRunRecord, LastRunStatus};

    let (svc, _) = service(asked());
    let mut task = create(&svc, request(mondays("09:30"), None, None));
    let failed = serde_json::json!({
        "firingId": "f", "runId": null, "threadId": null, "status": "failed",
        "dispatchStatus": "failed", "requestedAt": "2026-12-28T00:00:00Z", "error": "no model"
    });
    task.recent_runs = vec![serde_json::from_value::<LastRunRecord>(failed).unwrap()];
    task.last_run_status = LastRunStatus::Failed;
    let retry = |start| {
        let mut task = task.clone();
        task.starts_at_ms = start;
        let mut store = svc.store().lock().unwrap();
        store.update_task(&task).unwrap();
        apply_failure_backoff(
            &mut store,
            &task.id,
            asked(),
            (&task.schedule, &task.timing),
        );
        store.get_task(&task.id).unwrap().unwrap().next_run_at_ms
    };
    assert_ne!(retry(None), task.next_run_at_ms, "a retry comes sooner");
    assert_eq!(retry(Some(asked() + DAY)), task.next_run_at_ms);
}

#[test]
fn the_start_survives_a_restart_and_an_older_database_has_none() {
    let dir = tempfile::tempdir().unwrap();
    let start = asked() + 21 * DAY;
    let clock = || Some(Arc::new(asked) as Arc<dyn Fn() -> i64 + Send + Sync>);
    let id = {
        let svc = ScheduledTaskService::open(dir.path(), clock()).unwrap();
        create(&svc, request(hourly(), Some(start), None)).id
    };
    let svc = ScheduledTaskService::open(dir.path(), clock()).unwrap();
    assert_eq!(stored(&svc, &id).starts_at_ms, Some(start));
    let view = svc.get_task_view(&id).unwrap().unwrap();
    let sent = goat2_contracts::ScheduledTaskView::from(view.clone()).starts_at;
    assert!(sent.is_some() && sent == view.starts_at);
    assert_eq!(parse_starts_at(&sent.unwrap()), Ok(start));

    // A file written before the column existed opens with no start, and keeps one set afterwards.
    svc.store()
        .lock()
        .unwrap()
        .conn
        .execute_batch("ALTER TABLE scheduled_tasks DROP COLUMN starts_at_ms;")
        .unwrap();
    drop(svc);
    let mut store = ScheduleStore::open(dir.path()).unwrap();
    let mut task = store.get_task(&id).unwrap().unwrap();
    assert_eq!(task.starts_at_ms, None);
    task.starts_at_ms = Some(start);
    store.update_task(&task).unwrap();
    assert_eq!(store.get_task(&id).unwrap().unwrap(), task);
}

#[test]
fn a_start_needs_an_offset() {
    assert_eq!(parse_starts_at(" 1970-01-01T09:00:00.500+09:00 "), Ok(500));
    for bad in ["2027-01-18T09:00", "2027-01-18", "Monday", ""] {
        let error = parse_starts_at(bad).unwrap_err();
        assert!(error.starts_with("startsAt must be a time"), "{error}");
    }
}

#[test]
fn an_unconfirmed_claim_is_not_put_back_before_a_start_set_since() {
    use crate::scheduled_tasks::TimerClaim;

    let (svc, now) = service(asked());
    let monday = at(2027, 1, 4, 9, 30);
    let next = at(2027, 1, 11, 9, 30);
    // The claim of January 4 leaves January 11 as the next run, and so does each of these starts.
    let released = |starts_at_ms: Option<i64>, moved: bool| {
        now.store(asked(), Ordering::SeqCst);
        let id = create(&svc, request(mondays("09:30"), None, None)).id;
        now.store(monday, Ordering::SeqCst);
        let mut store = svc.store().lock().unwrap();
        if !moved {
            // As `schedule run` in the terminal does before the start.
            let mut task = store.get_task(&id).unwrap().unwrap();
            task.starts_at_ms = starts_at_ms;
            store.update_task(&task).unwrap();
        }
        let claimed = store.claim_due_tasks_if(monday, |task| task.id == id);
        let claim = TimerClaim::new(&claimed.unwrap()[0], monday);
        drop(store);
        if moved {
            let change = UpdateTaskRequest {
                starts_at_ms: Some(starts_at_ms),
                ..Default::default()
            };
            assert_eq!(
                update(&svc, &id, change).unwrap().next_run_at_ms,
                Some(next)
            );
        }
        let mut store = svc.store().lock().unwrap();
        store
            .release_claimed_tasks(&[claim], "no Hub", monday)
            .unwrap();
        store.get_task(&id).unwrap().unwrap().next_run_at_ms
    };
    let ahead = Some(at(2027, 1, 6, 0, 0));
    assert_eq!(released(None, false), Some(monday));
    assert_eq!(released(Some(asked()), true), Some(monday));
    assert_eq!(released(ahead, true), Some(next));
    assert_eq!(
        released(ahead, false),
        Some(monday),
        "a manual run stays due"
    );
}
