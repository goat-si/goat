use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use super::parse_expires_at;
use crate::scheduled_tasks::{
    CreateTaskRequest, ScheduleError, ScheduledTaskService, StoredSchedule, UpdateTaskRequest,
};

const START: i64 = 1_800_000_000_000;
const HOUR: i64 = 3_600_000;

/// A service whose clock the test moves.
fn service() -> (Arc<ScheduledTaskService>, Arc<AtomicI64>) {
    let now = Arc::new(AtomicI64::new(START));
    let clock = Arc::clone(&now);
    let svc = ScheduledTaskService::in_memory(Some(Arc::new(move || clock.load(Ordering::SeqCst))))
        .unwrap();
    (svc, now)
}

fn webhook() -> StoredSchedule {
    StoredSchedule::Webhook {
        signature: None,
        max_delivery_age_minutes: None,
        dedupe: None,
        filters: None,
        allow_checks_without_pull_request: None,
        capture_mode: None,
    }
}

fn create(
    svc: &ScheduledTaskService,
    schedule: StoredSchedule,
    end: Option<i64>,
) -> Result<String, ScheduleError> {
    svc.create_task(CreateTaskRequest {
        project_id: "p".into(),
        title: "t".into(),
        prompt: "Check it".into(),
        bound_thread_id: Some("thr-1".into()),
        schedule,
        expires_at_ms: end,
        ..Default::default()
    })
    .map(|view| view.scheduled_task_id)
}

fn hourly() -> StoredSchedule {
    StoredSchedule::Interval {
        every_ms: 3_600_000,
    }
}

fn turn_on(
    svc: &ScheduledTaskService,
    id: &str,
    end: Option<Option<i64>>,
) -> Result<(), ScheduleError> {
    svc.update_task(UpdateTaskRequest {
        id: id.into(),
        enabled: Some(true),
        expires_at_ms: end,
        ..Default::default()
    })
    .map(drop)
}

#[test]
fn an_expired_timer_is_not_claimed_before_the_ticker_turned_it_off() {
    let (svc, _) = service();
    let ends = create(&svc, hourly(), Some(START + HOUR / 4)).unwrap();
    let stays = create(&svc, hourly(), None).unwrap();
    let mut store = svc.store().lock().unwrap();
    for id in [&ends, &stays] {
        assert!(store.schedule_immediate_run(id, START).unwrap());
    }
    let claimed = store.claim_due_tasks(START + HOUR / 3).unwrap();
    let ids: Vec<_> = claimed.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, [stays.as_str()]);
    assert!(!store.schedule_immediate_run(&ends, START + HOUR).unwrap());
}

#[test]
fn the_ticker_wakes_for_an_end_and_turns_only_that_routine_off() {
    let (svc, now) = service();
    let hook = create(&svc, webhook(), Some(START + HOUR)).unwrap();
    let other = create(&svc, webhook(), Some(START + 2 * HOUR)).unwrap();
    let first_end = || svc.store().lock().unwrap().earliest_expiry_ms().unwrap();
    assert_eq!(first_end(), Some(START + HOUR));
    assert_eq!(svc.expire_due().unwrap(), 0);

    now.store(START + HOUR, Ordering::SeqCst);
    assert_eq!(svc.expire_due().unwrap(), 1);
    assert_eq!(svc.expire_due().unwrap(), 0, "once");
    let view = |id: &str| svc.get_task_view(id).unwrap().unwrap();
    assert!(!view(&hook).enabled && view(&other).enabled);
    assert_eq!(
        view(&hook).expires_at.as_deref(),
        Some("2027-01-15T09:00:00.000Z")
    );
    assert_eq!(first_end(), Some(START + 2 * HOUR));
}

#[test]
fn an_expired_routine_needs_a_later_end_to_run_again() {
    let (svc, now) = service();
    let id = create(&svc, hourly(), Some(START + HOUR)).unwrap();
    now.store(START + HOUR, Ordering::SeqCst);
    svc.expire_due().unwrap();
    assert!(matches!(
        turn_on(&svc, &id, None),
        Err(ScheduleError::InvalidRequest(_))
    ));
    assert!(
        svc.load_manual_task(&id, None).is_err(),
        "no manual run either"
    );

    turn_on(&svc, &id, Some(Some(START + 3 * HOUR))).unwrap();
    let task = svc.get_task(&id).unwrap().unwrap();
    assert!(task.live_at(START + HOUR) && task.next_run_at_ms.is_some());
    turn_on(&svc, &id, Some(None)).unwrap();
    assert_eq!(svc.get_task(&id).unwrap().unwrap().expires_at_ms, None);
}

#[test]
fn a_restored_bot_leaves_its_expired_routine_off() {
    let (svc, now) = service();
    let ended = create(&svc, hourly(), Some(START + HOUR)).unwrap();
    let open = create(&svc, hourly(), None).unwrap();
    let paused = svc.pause_tasks_for_thread("thr-1").unwrap();
    assert_eq!(paused.len(), 2);
    now.store(START + HOUR, Ordering::SeqCst);
    assert_eq!(svc.resume_tasks_by_ids(&paused, "thr-1").unwrap(), [open]);
    assert!(!svc.get_task(&ended).unwrap().unwrap().enabled);
}

#[test]
fn a_past_end_is_refused_and_an_omitted_one_is_kept() {
    let (svc, _) = service();
    assert!(matches!(
        create(&svc, hourly(), Some(START)),
        Err(ScheduleError::InvalidRequest(_))
    ));
    let id = create(&svc, hourly(), Some(START + HOUR)).unwrap();
    svc.update_task(UpdateTaskRequest {
        id: id.clone(),
        title: Some("renamed".into()),
        ..Default::default()
    })
    .unwrap();
    let kept = svc.get_task(&id).unwrap().unwrap().expires_at_ms;
    assert_eq!(kept, Some(START + HOUR));
}

#[test]
fn an_end_needs_an_offset() {
    assert_eq!(
        parse_expires_at(" 2027-01-15T18:00:00+09:00 "),
        Ok(START + HOUR)
    );
    for bad in ["2027-01-15T18:00", "tomorrow", ""] {
        assert!(parse_expires_at(bad).is_err(), "{bad}");
    }
}
