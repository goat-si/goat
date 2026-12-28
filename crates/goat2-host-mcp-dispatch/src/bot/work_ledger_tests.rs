//! Fake-clock tests of the bot work ledger and its watchdog (Wave 3 S3b).

use crate::HostMcp as _;
use goat2_host_bot::bot::HostBots as _;
use std::sync::Arc;

use goat2_contracts::{
    BotId, ChildReported, ChildResultStatus, ChildStarted, EngineConfig, InputSource, ItemId,
    LatestRunOutcome, LaunchLineage, LaunchLineageKind, LaunchLineageVia, LogEvent, ModelSelection,
    ParentRef, ProjectText, ProviderInstanceId, RequestId, RequestKind, RequestOpened,
    RequestOrigin, RunId, RuntimeMode, ThreadCard, ThreadCursor, ThreadId, ThreadKind,
};

use crate::core::{Host, HostOptions};
use goat2_host_bot::bot::watchdog::{self, Notice, WatchdogAlert, scan};
use goat2_host_bot::bot::work_ledger::{
    self, Admission, Observed, Promotion, RemoteSettled, WorkConfig, WorkLedger, WorkOrigin,
    WorkRequest, WorkState,
};

mod dismissed;
mod reactive_wait;

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const T0: i64 = 1_800_000_000_000;

#[tokio::test]
async fn terminal_preparation_during_start_promotes_queue_on_final_unmark() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let (bot, parent, card) = worker(&host, "First");
    work_ledger::with(&host, |l| l.set_max_lanes(&bot, 1));
    let mut hold = work_ledger::admit_child_start(&host, &parent, "First", "task", Some("first"))
        .unwrap()
        .unwrap();
    hold.bind(&card.id);
    hold.sending();
    assert!(
        work_ledger::admit_child_start(&host, &parent, "Second", "task", Some("second")).is_err()
    );
    assert!(
        work_ledger::admit_child_start(&host, &parent, "Third", "task", Some("third")).is_err()
    );
    let accepted: goat2_contracts::InputAccepted = serde_json::from_value(serde_json::json!({
        "inputId":"queued-input", "from":{"kind":"user"}, "mode":"followup", "text":"task", "clientRequestId":"input-key"
    })).unwrap();
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(serde_json::json!({"mode":"worktree","root":"/tmp","worktreePath":null,"branch":null,"baseRef":null,"managed":true,"preparation":"preparing"})).unwrap();
    let mut events = vec![LogEvent::InputAccepted(accepted)];
    events.extend(crate::worktree::wiring::prepared_events(
        &card.id,
        Some(workspace),
        Err(crate::worktree::prepare::PreparationFailure {
            error: "invalid".into(),
            can_retry: false,
            reason: goat2_contracts::PreparationFailureReason::Add,
            log: None,
            created: None,
            setup_script_approval: None,
        }),
    ));
    host.append(&card.id, events).unwrap();
    watchdog::observe(&host, &host.store().card(&card.id).unwrap(), T0);
    assert!(work_ledger::starting(&host, &card.id));
    work_ledger::with(&host, |l| {
        assert_eq!(
            l.entry_for_thread(&card.id).unwrap().state,
            WorkState::Running
        )
    });
    hold.started();
    work_ledger::with(&host, |l| {
        assert_eq!(
            l.entries
                .iter()
                .filter(|e| e.work_key == "second" && e.state == WorkState::Running)
                .count(),
            1
        );
        assert_eq!(
            l.entries
                .iter()
                .filter(|e| e.work_key == "third" && e.state == WorkState::Queued)
                .count(),
            1
        );
        assert_eq!(l.running(&bot), 1);
    });
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

#[tokio::test]
async fn archived_worker_is_not_a_work_row_but_queued_work_remains() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (b, _, card) = worker(&host, "Archived");
    work_ledger::with(&host, |l| {
        l.set_max_lanes(&b, 1);
        started(l, b.as_str(), "Archived", card.id.as_str(), T0);
        assert!(matches!(
            l.request(req(b.as_str(), "queued", WorkOrigin::Bot), T0),
            Admission::Queued { .. }
        ));
    });
    host.append(
        &card.id,
        vec![LogEvent::ThreadChanged(Box::new(
            goat2_contracts::ThreadChanged {
                archived_at: Some(Some("2026-12-13T00:00:00Z".into())),
                ..Default::default()
            },
        ))],
    )
    .unwrap();
    let rows = watchdog::work_rows(&host, &b);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].work_key, "queued");
    host.shutdown().await;
}

#[tokio::test]
async fn terminal_preparation_promotes_the_existing_queue_first() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let (b, parent, card) = worker(&host, "First");
    work_ledger::with(&host, |l| {
        l.set_max_lanes(&b, 1);
        started(l, b.as_str(), "First", card.id.as_str(), T0);
        assert!(matches!(
            l.request(req(b.as_str(), "Second", WorkOrigin::Bot), T0 + 1),
            Admission::Queued { .. }
        ));
    });
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(serde_json::json!({"mode":"worktree","root":"/tmp","worktreePath":null,"branch":null,"baseRef":null,"managed":true,"preparation":"preparing"})).unwrap();
    host.append(
        &card.id,
        crate::worktree::wiring::prepared_events(
            &card.id,
            Some(workspace),
            Err(crate::worktree::prepare::PreparationFailure {
                error: "invalid".into(),
                can_retry: false,
                reason: goat2_contracts::PreparationFailureReason::Add,
                log: None,
                created: None,
                setup_script_approval: None,
            }),
        ),
    )
    .unwrap();
    let result = work_ledger::admit_child_start(&host, &parent, "First", "new", Some("fresh"));
    assert!(result.is_err());
    work_ledger::with(&host, |l| {
        assert!(
            l.entries
                .iter()
                .any(|e| e.work_key == "second" && e.state == WorkState::Running)
        );
        assert!(
            l.entries
                .iter()
                .any(|e| e.work_key == "first" && e.state == WorkState::Queued)
        );
    });
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

#[tokio::test]
async fn terminal_preparation_frees_ledger_and_archived_rows_disappear() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let (b, parent, card) = worker(&host, "Failed setup");
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 1));
    work_ledger::with(&host, |l| {
        let mut request = req(b.as_str(), "Failed setup", WorkOrigin::Bot);
        request.request_id = Some(format!("key:{parent}:old"));
        assert!(matches!(l.request(request, T0), Admission::Start { .. }));
        assert!(l.bind(&b, "Failed setup", &card.id, T0));
    });
    let accepted: goat2_contracts::InputAccepted = serde_json::from_value(serde_json::json!({
        "inputId":"queued-input", "from":{"kind":"user"}, "mode":"followup", "text":"task", "clientRequestId":"input-key"
    })).unwrap();
    host.append(&card.id, vec![LogEvent::InputAccepted(accepted)])
        .unwrap();
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(serde_json::json!({"mode":"worktree","root":"/tmp","worktreePath":null,"branch":null,"baseRef":null,"managed":true,"preparation":"preparing"})).unwrap();
    host.append(
        &card.id,
        crate::worktree::wiring::prepared_events(
            &card.id,
            Some(workspace.clone()),
            Err(crate::worktree::prepare::PreparationFailure {
                error: "retryable".into(),
                can_retry: true,
                reason: goat2_contracts::PreparationFailureReason::Add,
                log: None,
                created: None,
                setup_script_approval: None,
            }),
        ),
    )
    .unwrap();
    let retryable =
        work_ledger::admit_child_start(&host, &parent, "Failed setup", "new task", Some("new"));
    assert!(retryable.is_err(), "retryable preparation keeps its lane");
    host.append(
        &card.id,
        crate::worktree::wiring::prepared_events(
            &card.id,
            Some(workspace),
            Err(crate::worktree::prepare::PreparationFailure {
                error: "invalid".into(),
                can_retry: false,
                reason: goat2_contracts::PreparationFailureReason::Add,
                log: None,
                created: None,
                setup_script_approval: None,
            }),
        ),
    )
    .unwrap();
    // More than four pages of later edits must not hide the terminal marker.
    host.append(
        &card.id,
        (0..300)
            .map(|i| {
                LogEvent::ThreadChanged(Box::new(goat2_contracts::ThreadChanged {
                    title: Some(format!("later edit {i}")),
                    ..Default::default()
                }))
            })
            .collect(),
    )
    .unwrap();
    let replay =
        work_ledger::admit_child_start(&host, &parent, "Failed setup", "task", Some("old"));
    assert!(
        replay.is_err(),
        "the same key still replays the original worker"
    );
    let fresh =
        work_ledger::admit_child_start(&host, &parent, "Failed setup", "new task", Some("new"));
    assert!(
        fresh.is_ok(),
        "a terminal preparation must release its lane before admission"
    );
    drop(fresh);
    work_ledger::with(&host, |l| {
        started(l, b.as_str(), "archived", card.id.as_str(), T0);
    });
    host.append(
        &card.id,
        vec![LogEvent::ThreadChanged(Box::new(
            goat2_contracts::ThreadChanged {
                archived_at: Some(Some("2026-12-13T00:00:00Z".into())),
                ..Default::default()
            },
        ))],
    )
    .unwrap();
    assert!(
        watchdog::work_rows(&host, &b)
            .iter()
            .all(|r| r.thread_id.as_ref() != Some(&card.id))
    );
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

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

#[test]
fn max_lanes_queue_is_fifo_and_each_freed_lane_promotes_exactly_one() {
    let mut l = WorkLedger::default();
    for i in 1..=4 {
        started(&mut l, "b", &format!("w{i}"), &format!("t{i}"), T0 + i);
    }
    assert_eq!(l.running(&bot("b")), 4, "default maxLanes is 4");
    assert_eq!(
        l.request(req("b", "w5", WorkOrigin::Bot), T0 + 5),
        Admission::Queued { position: 1 }
    );
    assert_eq!(
        l.request(req("b", "w6", WorkOrigin::Routine), T0 + 6),
        Admission::Queued { position: 2 }
    );
    // Another bot has its own lanes.
    assert!(matches!(
        l.request(req("other", "w5", WorkOrigin::Bot), T0 + 7),
        Admission::Start { .. }
    ));

    let p = l.ended(&thread("t2"), true, T0 + 10).expect("a lane freed");
    assert_eq!((p.work_key.as_str(), p.task.as_str()), ("w5", "do w5"));
    assert_eq!(p.target_machine.as_deref(), Some("mac-studio"));
    assert_eq!(l.running(&bot("b")), 4, "exactly one promoted");
    assert_eq!(l.queued(&bot("b")).len(), 1);
    assert!(l.bind(&bot("b"), "w5", &thread("t5"), T0 + 11));

    let p = l.ended(&thread("t1"), true, T0 + 12).expect("next in line");
    assert_eq!(p.work_key, "w6");
    assert!(l.queued(&bot("b")).is_empty());
    assert_eq!(l.ended(&thread("t3"), true, T0 + 13), None, "queue empty");
    assert_eq!(l.running(&bot("b")), 3);
    // Ending an unknown thread changes nothing.
    assert_eq!(l.ended(&thread("nope"), true, T0 + 14), None);
}

#[test]
fn max_lanes_is_configurable_per_bot_and_by_default() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 2,
        ..WorkConfig::default()
    });
    started(&mut l, "b", "a", "ta", T0);
    started(&mut l, "b", "b", "tb", T0);
    assert_eq!(
        l.request(req("b", "c", WorkOrigin::Bot), T0),
        Admission::Queued { position: 1 }
    );
    l.set_max_lanes(&bot("solo"), 1);
    started(&mut l, "solo", "x", "tx", T0);
    assert_eq!(
        l.request(req("solo", "y", WorkOrigin::Bot), T0),
        Admission::Queued { position: 1 }
    );
    l.set_max_lanes(&bot("solo"), 0);
    assert_eq!(l.lanes_for(&bot("solo")), 2, "0 = back to the default");
}

#[test]
fn an_abandoned_start_frees_its_lane_for_the_queue() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    assert!(matches!(
        l.request(req("b", "first", WorkOrigin::Bot), T0),
        Admission::Start { .. }
    ));
    assert_eq!(
        l.request(req("b", "second", WorkOrigin::Bot), T0 + 1),
        Admission::Queued { position: 1 }
    );
    let p = l.abandon(&bot("b"), "first", T0 + 2).expect("promoted");
    assert_eq!(p.work_key, "second");
    assert_eq!(l.abandon(&bot("b"), "first", T0 + 3), None, "already gone");
}

// --- STOPPED_AGAIN -------------------------------------------------------------------------------

#[test]
fn a_person_stop_blocks_automatic_reruns_for_24_hours() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "Nightly Deploy", "t1", T0);
    assert!(
        l.stop_by_person(&bot("b"), "nightly deploy", None, T0)
            .is_empty()
    );
    assert_eq!(l.running(&bot("b")), 0);
    let until = T0 + 24 * HOUR;
    for (origin, at) in [
        (WorkOrigin::Bot, T0 + HOUR),
        (WorkOrigin::Routine, T0 + 23 * HOUR),
        // The person's plain request is not a resume.
        (WorkOrigin::Person, until - 1),
    ] {
        assert_eq!(
            l.request(req("b", "  NIGHTLY   deploy ", origin), at),
            Admission::StoppedAgain { until_ms: until },
            "{origin:?}"
        );
    }
    // A bot cannot resume for the person.
    let mut retry = req("b", "nightly deploy", WorkOrigin::Bot);
    retry.resume = true;
    assert_eq!(
        l.request(retry, T0 + 2 * HOUR),
        Admission::StoppedAgain { until_ms: until }
    );
    // Other keys and other bots are not blocked.
    assert!(matches!(
        l.request(req("b", "nightly backup", WorkOrigin::Bot), T0 + HOUR),
        Admission::Start { .. }
    ));
    assert!(matches!(
        l.request(req("c", "nightly deploy", WorkOrigin::Bot), T0 + HOUR),
        Admission::Start { .. }
    ));
    // 24 hours later it may run again.
    assert!(matches!(
        l.request(req("b", "nightly deploy", WorkOrigin::Routine), until),
        Admission::Start { .. }
    ));
}

#[test]
fn only_the_persons_explicit_resume_lifts_a_stop_early() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "deploy", "t1", T0);
    l.stop_by_person(&bot("b"), "deploy", None, T0);
    let mut resume = req("b", "deploy", WorkOrigin::Person);
    resume.resume = true;
    assert!(matches!(
        l.request(resume, T0 + HOUR),
        Admission::Start { .. }
    ));
    assert_eq!(l.stopped_until(&bot("b"), "deploy", T0 + HOUR), None);

    l.stop_by_person(&bot("b"), "deploy", None, T0 + 2 * HOUR);
    assert!(l.resume(&bot("b"), "DEPLOY"));
    assert!(matches!(
        l.request(req("b", "deploy", WorkOrigin::Bot), T0 + 3 * HOUR),
        Admission::Start { .. }
    ));
}

#[test]
fn stopping_running_work_promotes_the_queue_and_a_queued_stop_frees_nothing() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    started(&mut l, "b", "a", "ta", T0);
    l.request(req("b", "b", WorkOrigin::Bot), T0);
    l.request(req("b", "c", WorkOrigin::Bot), T0);
    assert!(
        l.stop_by_person(&bot("b"), "c", None, T0 + 1).is_empty(),
        "queued"
    );
    let p = l
        .stop_by_person(&bot("b"), "a", None, T0 + 2)
        .into_iter()
        .next()
        .expect("lane freed");
    assert_eq!(p.work_key, "b");
    assert!(l.queued(&bot("b")).is_empty());
}

// --- JOINED_NOTE ---------------------------------------------------------------------------------

#[test]
fn a_second_request_for_running_or_queued_work_joins_it() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    started(&mut l, "b", "Fix CI", "t1", T0);
    assert_eq!(
        l.request(req("b", " fix   ci ", WorkOrigin::Bot), T0 + 1),
        Admission::JoinedNote {
            existing_thread_id: Some(thread("t1"))
        }
    );
    assert_eq!(l.running(&bot("b")), 1, "no second worker");
    assert_eq!(l.entries.len(), 1);

    // Queued work keeps the note and starts with it.
    assert_eq!(
        l.request(req("b", "docs", WorkOrigin::Bot), T0 + 2),
        Admission::Queued { position: 1 }
    );
    let mut note = req("b", "Docs", WorkOrigin::Routine);
    note.task = "also the README".into();
    assert_eq!(
        l.request(note, T0 + 3),
        Admission::JoinedNote {
            existing_thread_id: None
        }
    );
    assert_eq!(l.queued(&bot("b")).len(), 1);
    let p = l.ended(&thread("t1"), true, T0 + 4).expect("promoted");
    assert_eq!(p.notes, vec!["also the README".to_owned()]);
}

// --- Watchdog ------------------------------------------------------------------------------------

#[test]
fn a_stalled_worker_is_reported_once_after_v1s_20_minutes_and_progress_rearms_it() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "w", "t1", T0);
    // GOAT 1 channelWorkerStall.ts:10 STALLED_AFTER_MS (20 minutes).
    assert!(scan(&mut l, T0 + 20 * MIN - 1).is_empty());
    let alerts = scan(&mut l, T0 + 20 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::Stalled { thread_id: Some(t), last_progress_at_ms, .. }]
            if t == &thread("t1") && *last_progress_at_ms == T0),
        "{alerts:?}"
    );
    assert!(scan(&mut l, T0 + HOUR).is_empty(), "reported once");
    assert!(l.progress(&thread("t1"), T0 + HOUR));
    assert!(scan(&mut l, T0 + HOUR + 20 * MIN - 1).is_empty());
    assert_eq!(scan(&mut l, T0 + HOUR + 20 * MIN).len(), 1, "stalled again");
}

#[test]
fn a_worker_waiting_on_an_ask_is_not_stalled_but_the_ask_is_orphaned_after_30_minutes() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "w", "t1", T0);
    assert!(l.sync_asks(&thread("t1"), &["pending:t1:r1".into()], T0 + MIN));
    assert!(!l.sync_asks(&thread("t1"), &["pending:t1:r1".into()], T0 + 2 * MIN));
    assert!(
        scan(&mut l, T0 + 31 * MIN - 1).is_empty(),
        "no stall while asking"
    );
    let alerts = scan(&mut l, T0 + 31 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::OrphanedAsk { item_id, opened_at_ms, .. }]
            if item_id == "pending:t1:r1" && *opened_at_ms == T0 + MIN),
        "{alerts:?}"
    );
    assert!(scan(&mut l, T0 + 2 * HOUR).is_empty(), "reported once");
    // An ask answered in time never alerts.
    started(&mut l, "b", "w2", "t2", T0);
    l.sync_asks(&thread("t2"), &["decision:t2:r2".into()], T0);
    l.sync_asks(&thread("t2"), &[], T0 + 10 * MIN);
    l.progress(&thread("t2"), T0 + 10 * MIN);
    assert!(scan(&mut l, T0 + 24 * MIN).is_empty());
}

/// Akeru's SilenceWatchdog pattern: while the worker waits on a person (an open approval,
/// question or handoff), its 20-minute stall clock stands still, and the answer restarts it.
/// A person who takes longer than 20 minutes to answer never makes the worker "stalled" the
/// moment they answer; a worker that is silent while running is still reported.
#[test]
fn a_worker_waiting_on_a_person_past_20_minutes_is_not_stalled_but_a_silent_one_is() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "waiting", "t1", T0);
    started(&mut l, "b", "silent", "t2", T0);
    assert!(l.sync_asks(&thread("t1"), &["approval:t1:r1".into()], T0 + MIN));
    let alerts = scan(&mut l, T0 + 25 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::Stalled { thread_id: Some(t), .. }] if t == &thread("t2")),
        "only the silent running worker stalls: {alerts:?}"
    );
    // The person answers after 28 minutes: the ask closes (no new card version needed).
    assert!(l.sync_asks(&thread("t1"), &[], T0 + 29 * MIN));
    assert!(
        scan(&mut l, T0 + 29 * MIN).is_empty(),
        "the answer restarts the clock"
    );
    assert!(scan(&mut l, T0 + 49 * MIN - 1).is_empty());
    let alerts = scan(&mut l, T0 + 49 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::Stalled { thread_id: Some(t), last_progress_at_ms, .. }]
            if t == &thread("t1") && *last_progress_at_ms == T0 + 29 * MIN),
        "20 quiet minutes after the answer it stalls: {alerts:?}"
    );
}

/// Review R2 P2: a worker whose card shows open asks but whose fold could not be read may be
/// waiting on a person: no stall until a read settles its asks; asks gone by then were answered.
#[test]
fn a_worker_whose_asks_could_not_be_read_is_not_stalled_until_they_are() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "w", "t1", T0);
    assert!(l.asks_unread(&thread("t1")));
    assert!(!l.asks_unread(&thread("t1")), "marked once");
    assert!(scan(&mut l, T0 + HOUR).is_empty(), "no stall while unread");
    // Read again with the ask gone: answered now, the clock restarts.
    assert!(l.sync_asks(&thread("t1"), &[], T0 + HOUR));
    assert!(scan(&mut l, T0 + HOUR + 20 * MIN - 1).is_empty());
    assert_eq!(
        scan(&mut l, T0 + HOUR + 20 * MIN).len(),
        1,
        "silent again: stalled"
    );
}

#[test]
fn a_worker_that_ends_without_its_report_is_a_silent_death_after_the_grace() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "w", "t1", T0);
    assert_eq!(l.ended(&thread("t1"), false, T0 + MIN), None);
    assert_eq!(l.running(&bot("b")), 0, "an ended worker holds no lane");
    assert!(scan(&mut l, T0 + 3 * MIN - 1).is_empty());
    let alerts = scan(&mut l, T0 + 3 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::SilentDeath { thread_id, ended_at_ms, .. }]
            if thread_id == &thread("t1") && *ended_at_ms == T0 + MIN),
        "{alerts:?}"
    );
    assert!(l.entries.is_empty(), "reported dead, gone");
    assert!(scan(&mut l, T0 + HOUR).is_empty());

    // A report inside the grace: no alert.
    started(&mut l, "b", "w2", "t2", T0);
    l.ended(&thread("t2"), false, T0 + MIN);
    assert!(l.reported(&thread("t2"), None));
    assert!(scan(&mut l, T0 + HOUR).is_empty());
    // A worker that runs again: the new run is alive (its own entry), and the earlier run's
    // missing report is still due.
    started(&mut l, "b", "w3", "t3", T0);
    l.ended(&thread("t3"), false, T0 + MIN);
    l.observe_worker(&bot("b"), "w3", &thread("t3"), None, T0 + 2 * MIN);
    assert_eq!(
        l.entry_for_thread(&thread("t3")).map(|e| e.state),
        Some(WorkState::Running)
    );
    assert_eq!(l.running(&bot("b")), 1);
    let alerts = scan(&mut l, T0 + 5 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::SilentDeath { thread_id, ended_at_ms, .. }]
            if thread_id == &thread("t3") && *ended_at_ms == T0 + MIN),
        "{alerts:?}"
    );
    assert_eq!(
        l.entry_for_thread(&thread("t3")).map(|e| e.state),
        Some(WorkState::Running),
        "the new run is still watched"
    );
}

#[test]
fn runaway_fanout_pauses_automatic_delegation_and_is_reported_once() {
    let cfg = WorkConfig {
        fanout_limit: 3,
        max_lanes: 10,
        ..WorkConfig::default()
    };
    let mut l = WorkLedger::new(cfg);
    for i in 0..3 {
        assert!(matches!(
            l.request(req("b", &format!("w{i}"), WorkOrigin::Bot), T0 + i),
            Admission::Start { .. }
        ));
    }
    let until = T0 + 3 + cfg.fanout_pause_ms;
    assert_eq!(
        l.request(req("b", "w3", WorkOrigin::Bot), T0 + 3),
        Admission::FanoutPaused { until_ms: until }
    );
    assert_eq!(
        l.request(req("b", "w4", WorkOrigin::Routine), T0 + 4),
        Admission::FanoutPaused { until_ms: until }
    );
    // The person's own request still passes; another bot is not paused.
    assert!(matches!(
        l.request(req("b", "urgent", WorkOrigin::Person), T0 + 5),
        Admission::Start { .. }
    ));
    assert!(matches!(
        l.request(req("c", "w0", WorkOrigin::Bot), T0 + 5),
        Admission::Start { .. }
    ));
    let alerts = scan(&mut l, T0 + 6);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::RunawayFanout { bot_id, requested: 4, paused_until_ms, .. }]
            if bot_id == &bot("b") && *paused_until_ms == until),
        "{alerts:?}"
    );
    assert!(scan(&mut l, T0 + 7).is_empty(), "reported once");
    // (The work admitted at T0 is stalled by now; only the fan-out matters here.)
    assert!(
        scan(&mut l, until)
            .iter()
            .all(|a| !matches!(a, WatchdogAlert::RunawayFanout { .. })),
        "the pause ran out"
    );
    assert!(
        l.fanout
            .get(&bot("b"))
            .is_none_or(|f| f.paused_until_ms.is_none())
    );
    assert!(matches!(
        l.request(req("b", "w3", WorkOrigin::Bot), until),
        Admission::Start { .. }
    ));
}

#[test]
fn spread_out_delegation_never_trips_the_fanout_pause() {
    let mut l = WorkLedger::new(WorkConfig {
        fanout_limit: 3,
        max_lanes: 100,
        ..WorkConfig::default()
    });
    for i in 0..12 {
        assert!(matches!(
            l.request(
                req("b", &format!("w{i}"), WorkOrigin::Bot),
                T0 + i * 4 * MIN
            ),
            Admission::Start { .. }
        ));
    }
    assert!(
        scan(&mut l, T0 + HOUR)
            .iter()
            .all(|a| !matches!(a, WatchdogAlert::RunawayFanout { .. }))
    );
}

#[test]
fn workers_started_outside_the_ledger_are_tracked_and_count_toward_fanout() {
    let mut l = WorkLedger::new(WorkConfig {
        fanout_limit: 2,
        ..WorkConfig::default()
    });
    use work_ledger::Observed;
    assert_eq!(
        l.observe_worker(&bot("b"), "Review", &thread("t1"), None, T0),
        Observed::New {
            duplicate_of: None,
            tripped_fanout: false
        }
    );
    assert_eq!(
        l.observe_worker(&bot("b"), "Review", &thread("t1"), None, T0 + 1),
        Observed::Known
    );
    assert_eq!(
        l.observe_worker(&bot("b"), "review", &thread("t2"), None, T0 + 2),
        Observed::New {
            duplicate_of: Some(thread("t1")),
            tripped_fanout: false
        }
    );
    assert_eq!(
        l.observe_worker(&bot("b"), "lint", &thread("t3"), None, T0 + 3),
        Observed::New {
            duplicate_of: None,
            tripped_fanout: true
        }
    );
    // A reserved start takes the worker instead of counting it twice.
    l.request(req("b", "deploy", WorkOrigin::Person), T0 + 4);
    assert_eq!(
        l.observe_worker(&bot("b"), "Deploy", &thread("t4"), None, T0 + 5),
        Observed::Bound
    );
    l.stop_by_person(&bot("b"), "deploy", None, T0 + 6);
    assert_eq!(
        l.observe_worker(&bot("b"), "deploy", &thread("t5"), None, T0 + 7),
        Observed::StoppedAgain {
            until_ms: T0 + 6 + 24 * HOUR
        }
    );
}

// --- Persistence ---------------------------------------------------------------------------------

#[test]
fn the_ledger_survives_a_restart_without_repeating_alerts() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(work_ledger::FILE);
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    started(&mut l, "b", "slow", "t1", T0);
    l.request(req("b", "next", WorkOrigin::Bot), T0 + 1);
    started(&mut l, "c", "dead", "t2", T0);
    l.ended(&thread("t2"), false, T0);
    l.stop_by_person(&bot("c"), "halted", None, T0);
    assert_eq!(
        scan(&mut l, T0 + 20 * MIN).len(),
        2,
        "stalled + silent death"
    );
    l.save(&file).unwrap();

    let mut back = WorkLedger::load(&file).unwrap();
    assert_eq!(back, l);
    assert!(
        scan(&mut back, T0 + 21 * MIN).is_empty(),
        "no repeat after restart"
    );
    assert_eq!(
        back.request(req("c", "halted", WorkOrigin::Bot), T0 + HOUR),
        Admission::StoppedAgain {
            until_ms: T0 + 24 * HOUR
        }
    );
    let p = back
        .ended(&thread("t1"), true, T0 + 20 * MIN)
        .expect("queue kept");
    assert_eq!(p.work_key, "next");
    // The sequence goes on, so FIFO order holds across restarts.
    back.request(req("b", "later", WorkOrigin::Bot), T0 + 21 * MIN);
    assert!(
        back.entries
            .iter()
            .map(|e| e.seq)
            .collect::<Vec<_>>()
            .is_sorted()
    );
    assert_eq!(
        WorkLedger::load(&dir.path().join("missing.json")).unwrap(),
        WorkLedger::default()
    );
}

#[test]
fn notices_are_queued_once_even_after_delivery() {
    let mut l = WorkLedger::default();
    let promotion = Promotion {
        seq: 7,
        bot_id: bot("b"),
        work_key: "w".into(),
        task: "do w".into(),
        notes: vec!["note".into()],
        target_machine: None,
    };
    watchdog::enqueue_promotion(&mut l, promotion.clone(), T0);
    watchdog::enqueue_promotion(&mut l, promotion.clone(), T0);
    assert_eq!(l.outbox.len(), 1);
    let text = watchdog::bot_text(&l.outbox[0].notice).unwrap();
    assert!(
        text.contains("do w") && text.contains("Joined note: note"),
        "{text}"
    );
    l.sent.push(l.outbox.remove(0).id);
    watchdog::enqueue_promotion(&mut l, promotion, T0);
    assert!(l.outbox.is_empty(), "delivered ids are remembered");
}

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
    opts.bot_runtime = Some(goat2_host_bot::BotService::FACTORY);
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
        additional_workspace_roots: None,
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

#[tokio::test]
async fn persisted_live_events_ring_but_replay_does_not() {
    use crate::push::{doorbell::Doorbell, sign::PushKind};
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, bot, worker) = worker(&host, "push");
    let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
    assert!(
        host.set_doorbell(Doorbell::recording(recorded.clone()))
            .is_ok()
    );
    let notify = |kind| {
        LogEvent::UserNotified(goat2_contracts::UserNotified {
            work: None,
            run_id: None,
            kind,
            text: "test".into(),
            source: None,
            stall: None,
            webhook: None,
        })
    };
    host.append(
        &bot,
        vec![
            notify(goat2_contracts::NotifyKind::Result),
            notify(goat2_contracts::NotifyKind::Ack),
        ],
    )
    .unwrap();
    host.append(
        &worker.id,
        vec![notify(goat2_contracts::NotifyKind::Result)],
    )
    .unwrap();
    host.append_replay(&bot, vec![notify(goat2_contracts::NotifyKind::Result)])
        .unwrap();
    let request = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        code_cell_approval: None,
        opened_at: None,
        request_id: RequestId::new("push-req"),
        run_id: None,
        item_id: None,
        kind: RequestKind::Decision,
        summary: "choose".into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Agent),
        expires_at: None,
        secret: None,
        handoff: None,
    };
    host.append(&worker.id, vec![LogEvent::RequestOpened(request.clone())])
        .unwrap();
    assert_eq!(*recorded.lock().unwrap(), vec![PushKind::BotReply]);

    let mut bot_request = request.clone();
    bot_request.request_id = RequestId::new("bot-request");
    host.append(&bot, vec![LogEvent::RequestOpened(bot_request)])
        .unwrap();
    assert_eq!(
        *recorded.lock().unwrap(),
        vec![PushKind::BotReply, PushKind::NeedsYou]
    );

    let coding = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::User,
            title: "Coding".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine(),
        },
    )
    .unwrap();
    let mut approval = request.clone();
    approval.request_id = RequestId::new("coding-approval");
    approval.kind = RequestKind::Approval;
    host.append(&coding.id, vec![LogEvent::RequestOpened(approval.clone())])
        .unwrap();
    assert_eq!(
        recorded
            .lock()
            .unwrap()
            .iter()
            .filter(|k| **k == PushKind::NeedsYou)
            .count(),
        2
    );

    approval.request_id = RequestId::new("worker-approval");
    host.append(&worker.id, vec![LogEvent::RequestOpened(approval)])
        .unwrap();
    assert_eq!(
        recorded
            .lock()
            .unwrap()
            .iter()
            .filter(|k| **k == PushKind::NeedsYou)
            .count(),
        3
    );
    host.shutdown().await;
}

#[tokio::test]
async fn append_without_doorbell_accepts_many_events() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, bot, _) = worker(&host, "no-push");
    filler(&host, &bot, 100);
    host.shutdown().await;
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

#[tokio::test]
async fn host_admission_is_kept_on_disk_across_a_host_restart() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let b = host.bots_snapshot()[0].bot_id.clone();
    let ask = |key: &str| WorkRequest {
        bot_id: b.clone(),
        work_key: key.into(),
        target_machine: None,
        task: format!("do {key}"),
        origin: WorkOrigin::Bot,
        resume: false,
        request_id: None,
        remote: false,
    };
    for i in 0..4 {
        assert!(matches!(
            work_ledger::admit(&host, ask(&format!("w{i}")), T0).unwrap(),
            Admission::Start { .. }
        ));
    }
    assert_eq!(
        work_ledger::admit(&host, ask("w4"), T0).unwrap(),
        Admission::Queued { position: 1 }
    );
    assert!(work_ledger::bind(&host, &b, "w0", &thread("t0"), T0).unwrap());
    work_ledger::stop(&host, &b, "w0", T0).unwrap();
    host.shutdown().await;
    drop(host);

    let host = test_host(dir.path()).await;
    assert_eq!(
        work_ledger::admit(&host, ask("w0"), T0 + HOUR).unwrap(),
        Admission::StoppedAgain {
            until_ms: T0 + 24 * HOUR
        }
    );
    // The stop promoted w4 into the freed lane, and the promotion waits for delivery.
    work_ledger::with(&host, |l| {
        assert!(l.queued(&b).is_empty());
        assert_eq!(l.running(&b), 4);
        assert!(
            matches!(&l.outbox[..], [o] if matches!(&o.notice, Notice::Promoted { promotion } if promotion.work_key == "w4"))
        );
    });
    assert!(work_ledger::resume(&host, &b, "w0").unwrap());
    host.shutdown().await;
}

#[tokio::test]
async fn a_worker_that_dies_without_a_report_wakes_its_bot_once() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (b, bot_thread, card) = worker(&host, "Build Release");
    assert!(!watchdog::observe(&host, &running(&card), T0));
    work_ledger::with(&host, |l| {
        let e = l.entry_for_thread(&card.id).expect("tracked");
        assert_eq!(
            (e.bot_id.clone(), e.work_key.as_str()),
            (b.clone(), "build release")
        );
    });
    watchdog::observe(&host, &running(&card), T0 + MIN);
    // The run ends; the bot's log still lists the worker as unreported.
    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Failed), T0 + 2 * MIN);
    assert!(
        watchdog::tick(&host, T0 + 3 * MIN).is_empty(),
        "inside the grace"
    );
    let alerts = watchdog::tick(&host, T0 + 4 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::SilentDeath { thread_id, .. }] if thread_id == &card.id)
    );
    watchdog::flush(&host, T0 + HOUR).await;
    let id = format!("bot-watchdog:silent:{}:{}", card.id, T0 + 2 * MIN);
    assert_eq!(
        input_ids(&host, &bot_thread)
            .iter()
            .filter(|i| **i == id)
            .count(),
        1
    );
    assert!(watchdog::tick(&host, T0 + HOUR).is_empty());
    watchdog::flush(&host, T0 + HOUR).await;
    assert_eq!(
        input_ids(&host, &bot_thread)
            .iter()
            .filter(|i| **i == id)
            .count(),
        1,
        "woken once"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_worker_whose_report_arrived_is_done_without_an_alert() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, bot_thread, card) = worker(&host, "Docs");
    watchdog::observe(&host, &running(&card), T0);
    // The host's child.reported line takes the worker off the bot's unreported list.
    host.append(
        &bot_thread,
        vec![LogEvent::ChildReported(ChildReported {
            child_thread_id: card.id.clone(),
            child_run_id: Some(RunId::new("run-1")),
            status: ChildResultStatus::Completed,
            summary: "done".into(),
            child_cursor: ThreadCursor {
                epoch: host.store().thread_epoch(&card.id).unwrap(),
                seq: 1,
            },
        })],
    )
    .unwrap();
    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Completed), T0 + MIN);
    work_ledger::with(&host, |l| assert!(l.entries.is_empty(), "reported: done"));
    assert!(watchdog::tick(&host, T0 + HOUR).is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn a_person_stop_seen_on_the_card_blocks_the_work_for_a_day() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (b, bot_thread, card) = worker(&host, "Migrate DB");
    watchdog::observe(&host, &running(&card), T0);
    watchdog::observe(
        &host,
        &ended(&card, LatestRunOutcome::StoppedByPerson),
        T0 + MIN,
    );
    let blocked = work_ledger::with(&host, |l| l.stopped_until(&b, "migrate db", T0 + HOUR));
    assert_eq!(blocked, Some(T0 + MIN + 24 * HOUR));
    // The bot starts the same work again in a new worker: it is told, once.
    let (_, _, again) = worker(&host, "Migrate DB");
    assert!(watchdog::observe(&host, &running(&again), T0 + HOUR));
    assert!(!watchdog::observe(&host, &running(&again), T0 + HOUR + 1));
    // The repeat is advisory, so it stays supervised like any worker.
    work_ledger::with(&host, |l| {
        assert_eq!(
            l.entry_for_thread(&again.id).map(|e| e.state),
            Some(WorkState::Running)
        );
    });
    let alerts = watchdog::tick(&host, T0 + HOUR + 21 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::Stalled { thread_id: Some(t), .. }] if t == &again.id),
        "{alerts:?}"
    );
    watchdog::flush(&host, T0 + HOUR).await;
    let id = format!("bot-work:stopped-again:{}", again.id);
    assert!(input_ids(&host, &bot_thread).contains(&id));
    host.shutdown().await;
}

#[tokio::test]
async fn an_ask_the_bot_left_unanswered_is_escalated_to_the_person() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, _, card) = worker(&host, "Pick a vendor");
    let request = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        code_cell_approval: None,
        opened_at: None,
        request_id: RequestId::new("req-1"),
        run_id: None,
        item_id: None,
        kind: RequestKind::Decision,
        summary: "Which vendor?".into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Agent),
        expires_at: None,
        secret: None,
        handoff: None,
    };
    host.append(&card.id, vec![LogEvent::RequestOpened(request.clone())])
        .unwrap();
    super::routing::opened(host.clone(), card.id.clone(), request.clone()).await;
    let item = super::decisions::item_id(&card.id, &request);
    assert!(super::routing::route(&host, &item).is_some_and(|r| r.escalation.is_none()));

    let live = running(&host.store().card(&card.id).unwrap());
    assert_eq!(live.open_asks, 1);
    watchdog::observe(&host, &live, T0);
    assert!(watchdog::tick(&host, T0 + 29 * MIN).is_empty());
    let alerts = watchdog::tick(&host, T0 + 30 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::OrphanedAsk { item_id, .. }] if item_id == &item)
    );
    watchdog::flush(&host, T0 + HOUR).await;
    let escalation = super::routing::route(&host, &item).and_then(|r| r.escalation);
    assert_eq!(escalation.map(|e| e.by), Some("GOAT watchdog".to_owned()));
    host.shutdown().await;
}

#[tokio::test]
async fn the_supervisor_follows_the_cards_stream() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let mut relay = host.subscribe_card_updates();
    let (_, _, card) = worker(&host, "Watch me");
    // The store relays its own cards asynchronously: let the worker's newest real card pass
    // first, so a stale idle card cannot arrive after the synthetic ones below (bounded wait).
    let newest = host.store().card(&card.id).unwrap().card_seq;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let update = tokio::time::timeout_at(deadline, relay.recv())
            .await
            .expect("the worker's card is relayed")
            .expect("cards channel open");
        if let crate::api::CardUpdate::Changed(c) = update
            && c.id == card.id
            && c.card_seq >= newest
        {
            break;
        }
    }
    watchdog::start_supervisor(&host);
    let tracked = |state: Option<WorkState>| {
        let host = host.clone();
        let id = card.id.clone();
        async move {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                let now = work_ledger::with(&host, |l| l.entry_for_thread(&id).map(|e| e.state));
                if now == state {
                    return true;
                }
                if tokio::time::Instant::now() > deadline {
                    return false;
                }
                // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core bot/work_ledger_tests.rs
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        }
    };
    let send = |c: ThreadCard| {
        let _ = host
            .card_sender()
            .send(crate::api::CardUpdate::Changed(Arc::new(c)));
    };
    send(running(&card));
    assert!(
        tracked(Some(WorkState::Running)).await,
        "a running worker is tracked"
    );
    send(ended(&card, LatestRunOutcome::Failed));
    assert!(tracked(Some(WorkState::Ended)).await, "its end is seen");
    let _ = host.card_sender().send(crate::api::CardUpdate::Removed {
        thread_id: card.id.clone(),
        card_seq: u64::MAX,
    });
    host.shutdown().await;
}

/// Polls until `done`, at most 10 s of real time: the supervisor's store reads run on blocking
/// threads, so with the clock paused a fixed number of yields can end before they do.
async fn poll_until(mut done: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !done() {
        if std::time::Instant::now() > deadline {
            return false;
        }
        tokio::task::yield_now().await;
        // discipline-allow: test-fixed-sleep a 1 ms step of a bounded poll on the supervisor's own state, not a wait for child output
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    true
}

/// Perf-R8: with no delegated work, stop record, notice or catch-up left the supervisor's 30 s
/// tick is not armed: an idle host never runs it.
#[tokio::test(flavor = "current_thread")]
async fn an_idle_supervisor_never_ticks() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    watchdog::start_supervisor(&host);
    assert!(
        poll_until(|| watchdog::armed(&host).0 > 0).await,
        "the supervisor looked"
    );
    assert!(!watchdog::armed(&host).1);
    tokio::time::pause();
    for _ in 0..5 {
        tokio::time::advance(watchdog::TICK).await;
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }
    assert_eq!(watchdog::ticks(&host), 0, "no tick without work");
    tokio::time::resume();
    host.shutdown().await;
}

/// Perf-R8: a worker the ledger tracks arms the supervisor's tick again.
#[tokio::test(flavor = "current_thread")]
async fn tracked_work_arms_the_supervisor_tick() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, _, card) = worker(&host, "Watch me");
    watchdog::start_supervisor(&host);
    let _ = host
        .card_sender()
        .send(crate::api::CardUpdate::Changed(Arc::new(running(&card))));
    assert!(
        poll_until(|| watchdog::armed(&host).1).await,
        "the tracked worker arms the tick"
    );
    tokio::time::pause();
    // Past the deadline the supervisor set when it armed (the paused clock may have moved since).
    tokio::time::advance(watchdog::TICK + std::time::Duration::from_secs(1)).await;
    assert!(
        poll_until(|| watchdog::ticks(&host) > 0).await,
        "the tick runs while work is tracked"
    );
    tokio::time::resume();
    host.shutdown().await;
}

/// Review R1 P1: work admitted while the supervisor sleeps (no card to wake it: queued, or a
/// remote worker) arms its tick through the ledger itself.
#[tokio::test(flavor = "current_thread")]
async fn work_admitted_while_the_supervisor_sleeps_arms_its_tick() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    watchdog::start_supervisor(&host);
    assert!(
        poll_until(|| watchdog::armed(&host).0 > 0).await,
        "the supervisor looked"
    );
    tokio::time::pause();
    tokio::time::advance(watchdog::TICK).await;
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert_eq!(watchdog::ticks(&host), 0, "asleep with an empty ledger");
    work_ledger::change(&host, |l| {
        l.request(req("bot-1", "k1", WorkOrigin::Bot), watchdog::now_ms())
    })
    .unwrap();
    assert!(
        poll_until(|| watchdog::armed(&host).1).await,
        "the admitted work armed the tick"
    );
    // Past the deadline the supervisor set when it armed (the paused clock may have moved since).
    tokio::time::advance(watchdog::TICK + std::time::Duration::from_secs(1)).await;
    assert!(
        poll_until(|| watchdog::ticks(&host) > 0).await,
        "the tick runs"
    );
    tokio::time::resume();
    host.shutdown().await;
}

#[test]
fn a_person_stop_of_one_duplicate_keeps_the_other_and_frees_each_lane_once() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 2,
        ..WorkConfig::default()
    });
    l.observe_worker(&bot("b"), "dup", &thread("t1"), None, T0);
    l.observe_worker(&bot("b"), "dup", &thread("t2"), None, T0);
    assert_eq!(
        l.request(req("b", "q1", WorkOrigin::Bot), T0),
        Admission::Queued { position: 1 }
    );
    l.request(req("b", "q2", WorkOrigin::Bot), T0);
    l.request(req("b", "q3", WorkOrigin::Bot), T0);
    // The person stops t1: t2 keeps running and stays tracked; one lane, one promotion.
    let p = l.stop_by_person(&bot("b"), "dup", Some(&thread("t1")), T0 + 1);
    assert_eq!(
        p.iter().map(|p| p.work_key.as_str()).collect::<Vec<_>>(),
        ["q1"]
    );
    assert!(l.entry_for_thread(&thread("t2")).is_some());
    assert!(l.stopped_until(&bot("b"), "dup", T0 + 2).is_some());
    // Stopping the key frees every lane it held, each to the next in line.
    l.bind(&bot("b"), "q1", &thread("tq1"), T0 + 2);
    let p = l.stop_by_person(&bot("b"), "dup", None, T0 + 3);
    assert_eq!(
        p.iter().map(|p| p.work_key.as_str()).collect::<Vec<_>>(),
        ["q2"]
    );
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

#[tokio::test]
async fn a_notice_that_fails_is_kept_retried_with_backoff_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, bot_thread, card) = worker(&host, "Flaky");
    watchdog::observe(&host, &running(&card), T0);
    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Failed), T0 + MIN);
    assert_eq!(watchdog::tick(&host, T0 + 3 * MIN).len(), 1);
    let id = format!("bot-watchdog:silent:{}:{}", card.id, T0 + MIN);
    let calls = std::sync::atomic::AtomicU32::new(0);
    let fail = |_o: watchdog::Outgoing| {
        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        async { Err::<(), String>("bot thread busy".into()) }
    };
    // Ten failures in a row: never dropped, each retry later than the one before.
    let mut now = T0 + 3 * MIN;
    let mut last_due = now;
    for attempt in 1..=10_u32 {
        watchdog::flush_with(&host, now, fail).await;
        let (attempts, due) = work_ledger::with(&host, |l| {
            let o = l.outbox.iter().find(|o| o.id == id).expect("kept");
            (o.attempts, o.next_attempt_at_ms)
        });
        assert_eq!(attempts, attempt);
        assert!(due > last_due && due - now <= watchdog::RETRY_MAX_MS);
        // Not due yet: not tried.
        watchdog::flush_with(&host, due - 1, fail).await;
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            attempt,
            "tried only when due"
        );
        last_due = due;
        now = due;
    }
    host.shutdown().await;
    drop(host);

    let host = test_host(dir.path()).await;
    let kept = work_ledger::with(&host, |l| l.outbox.iter().any(|o| o.id == id));
    assert!(kept, "the outbox is on disk");
    watchdog::flush(&host, now).await;
    assert_eq!(
        input_ids(&host, &bot_thread)
            .iter()
            .filter(|i| **i == id)
            .count(),
        1
    );
    work_ledger::with(&host, |l| assert!(l.outbox.is_empty()));
    host.shutdown().await;
}

#[tokio::test]
async fn an_escalation_that_cannot_be_written_is_retried_not_acknowledged() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, _, card) = worker(&host, "Choose");
    let request = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        code_cell_approval: None,
        opened_at: None,
        request_id: RequestId::new("req-9"),
        run_id: None,
        item_id: None,
        kind: RequestKind::Question,
        summary: "Which one?".into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Agent),
        expires_at: None,
        secret: None,
        handoff: None,
    };
    host.append(&card.id, vec![LogEvent::RequestOpened(request.clone())])
        .unwrap();
    super::routing::opened(host.clone(), card.id.clone(), request.clone()).await;
    let item = super::decisions::item_id(&card.id, &request);
    watchdog::observe(&host, &running(&host.store().card(&card.id).unwrap()), T0);
    assert_eq!(watchdog::tick(&host, T0 + 30 * MIN).len(), 1);
    // The route table cannot be written: a directory sits where the file goes.
    let routes = dir.path().join("decision-routes.json");
    let _ = std::fs::remove_file(&routes);
    std::fs::create_dir(&routes).unwrap();
    std::fs::write(routes.join("block"), b"x").unwrap();
    watchdog::flush(&host, T0 + 30 * MIN).await;
    assert!(super::routing::route(&host, &item).is_some_and(|r| r.escalation.is_none()));
    let due = work_ledger::with(&host, |l| {
        let o = l
            .outbox
            .iter()
            .find(|o| o.id == format!("bot-watchdog:orphaned:{item}"));
        o.map(|o| (o.attempts, o.next_attempt_at_ms))
    });
    let (attempts, due) = due.expect("kept for retry");
    assert_eq!(attempts, 1);
    std::fs::remove_dir_all(&routes).unwrap();
    watchdog::flush(&host, due).await;
    let escalation = super::routing::route(&host, &item).and_then(|r| r.escalation);
    assert_eq!(escalation.map(|e| e.by), Some("GOAT watchdog".to_owned()));
    work_ledger::with(&host, |l| assert!(l.outbox.is_empty()));
    host.shutdown().await;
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
        quoted_message: None,
        trigger: None,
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
    // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core bot/work_ledger_tests.rs
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
}

#[tokio::test]
async fn a_launched_worker_needs_a_final_report_of_this_run_on_its_launcher() {
    use crate::api::OriginReportStatus::{Completed, Failed, NeedsInput, Progress};
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let state = |t: &ThreadId| work_ledger::with(&host, |l| l.entry_for_thread(t).map(|e| e.state));

    // Progress and needs_input are not results; a final report of an earlier run is not this
    // run's: completed without a result of its own = silent death.
    // Progress and needs_input only defer the alert for the stall window after them
    // (work_ledger_tests/reactive_wait.rs): the tick comes after that window, whichever of the
    // real clock (the reports' times) and the fake T0 is later.
    let (bot_thread, quiet) = launched(&host, "Quiet");
    child_report(&host, &bot_thread, &quiet.id, Completed, None).await;
    tick_ms().await;
    let card = running_since_now(&quiet, "run-q");
    tick_ms().await;
    watchdog::observe(&host, &card, T0);
    child_report(&host, &bot_thread, &quiet.id, Progress, None).await;
    child_report(&host, &bot_thread, &quiet.id, NeedsInput, None).await;
    child_report(&host, &bot_thread, &quiet.id, Completed, Some("run-older")).await;
    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Completed), T0 + MIN);
    assert_eq!(state(&quiet.id), Some(WorkState::Ended));
    let past_the_wait = T0.max(chrono::Utc::now().timestamp_millis()) + 30 * MIN;
    let alerts = watchdog::tick(&host, past_the_wait);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::SilentDeath { thread_id, .. }] if thread_id == &quiet.id),
        "{alerts:?}"
    );

    // The worker reported before the supervisor processed its running card: still counts.
    let (_, early) = launched(&host, "Early");
    let card = running_since_now(&early, "run-e");
    tick_ms().await;
    child_report(&host, &bot_thread, &early.id, Failed, None).await;
    watchdog::observe(&host, &card, T0);
    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Failed), T0 + MIN);
    assert_eq!(state(&early.id), None, "reported: done");

    // The completion watcher's wake for exactly this run, landing inside the grace.
    let (_, late) = launched(&host, "Late");
    let card = running_since_now(&late, "run-l");
    watchdog::observe(&host, &card, T0);
    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Completed), T0 + MIN);
    child_report(&host, &bot_thread, &late.id, Completed, Some("run-l")).await;
    assert!(watchdog::tick(&host, T0 + HOUR).is_empty());
    assert_eq!(state(&late.id), None);
    host.shutdown().await;
}

#[tokio::test]
async fn a_thread_that_dies_silently_twice_wakes_its_bot_twice() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, bot_thread, card) = worker(&host, "Twice");
    let silent = |host: &Host| {
        input_ids(host, &bot_thread)
            .into_iter()
            .filter(|i| i.starts_with(&format!("bot-watchdog:silent:{}:", card.id)))
            .count()
    };
    watchdog::observe(&host, &running(&card), T0);
    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Failed), T0 + MIN);
    assert_eq!(watchdog::tick(&host, T0 + 3 * MIN).len(), 1);
    watchdog::flush(&host, T0 + 3 * MIN).await;
    assert_eq!(silent(&host), 1);
    // The same thread runs again and dies again.
    watchdog::observe(&host, &running(&card), T0 + HOUR);
    watchdog::observe(
        &host,
        &ended(&card, LatestRunOutcome::Failed),
        T0 + HOUR + MIN,
    );
    assert_eq!(watchdog::tick(&host, T0 + HOUR + 3 * MIN).len(), 1);
    watchdog::flush(&host, T0 + HOUR + 3 * MIN).await;
    assert_eq!(silent(&host), 2);
    host.shutdown().await;
}

#[tokio::test]
async fn a_failed_write_leaves_no_decision_behind() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let b = host.bots_snapshot()[0].bot_id.clone();
    let ask = WorkRequest {
        bot_id: b.clone(),
        work_key: "deploy".into(),
        target_machine: None,
        task: "deploy".into(),
        origin: WorkOrigin::Bot,
        resume: false,
        request_id: None,
        remote: false,
    };
    // The ledger is loaded, then its file cannot be written: a directory sits where it goes.
    work_ledger::with(&host, |_| ());
    let file = dir.path().join(work_ledger::FILE);
    std::fs::create_dir(&file).unwrap();
    std::fs::write(file.join("block"), b"x").unwrap();
    assert!(work_ledger::admit(&host, ask.clone(), T0).is_err());
    work_ledger::with(&host, |l| {
        assert!(l.entries.is_empty(), "no lane reserved");
        assert!(l.fanout.is_empty(), "nothing counted");
    });
    std::fs::remove_dir_all(&file).unwrap();
    assert_eq!(
        work_ledger::admit(&host, ask, T0 + 1).unwrap(),
        Admission::Start {
            work_key: "deploy".into()
        },
        "a retry starts the work, it does not join a phantom"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_card_version_seen_before_is_not_progress() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, _, card) = worker(&host, "Slow");
    let first = running(&card);
    watchdog::observe(&host, &first, T0);
    // The same card again (a lag or a restart serves it again): the stall clock keeps running.
    watchdog::observe(&host, &first, T0 + 10 * MIN);
    let alerts = watchdog::tick(&host, T0 + 20 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::Stalled { .. }]),
        "{alerts:?}"
    );
    // A newer card is progress.
    let mut newer = first.clone();
    newer.card_seq += 1;
    watchdog::observe(&host, &newer, T0 + 21 * MIN);
    assert!(watchdog::tick(&host, T0 + 30 * MIN).is_empty());
    host.shutdown().await;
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

#[tokio::test]
async fn runs_missed_while_the_stream_lagged_are_caught_up_once() {
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    // The supervisor looked at every card up to here.
    watchdog::reconcile(&host, now);
    // Then, unseen: one worker ran and the person stopped it; another ran and died unreported.
    let (b, _, stopped) = worker(&host, "Reindex");
    whole_run(
        &host,
        &stopped.id,
        "run-s",
        finished("run-s", RunOutcome::Interrupted, true),
    );
    let (_, _, dead) = worker(&host, "Crunch");
    whole_run(
        &host,
        &dead.id,
        "run-d",
        finished("run-d", RunOutcome::Failed, false),
    );

    watchdog::reconcile(&host, now + 1);
    work_ledger::with(&host, |l| {
        assert!(
            l.stopped_until(&b, "reindex", now + HOUR).is_some(),
            "the stop blocks"
        );
        assert_eq!(
            l.entry_for_thread(&dead.id).map(|e| e.state),
            Some(WorkState::Ended)
        );
    });
    let alerts = watchdog::tick(&host, now + 3 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::SilentDeath { thread_id, .. }] if thread_id == &dead.id),
        "{alerts:?}"
    );
    // Caught up once: another pass (the cards changed again since) changes nothing.
    work_ledger::with(&host, |l| l.card_cursor = Some(0));
    watchdog::reconcile(&host, now + 4 * MIN);
    work_ledger::with(&host, |l| assert!(l.entry_for_thread(&dead.id).is_none()));
    assert!(watchdog::tick(&host, now + HOUR).is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn the_first_start_leaves_history_alone() {
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (b, _, old) = worker(&host, "Old work");
    whole_run(
        &host,
        &old.id,
        "run-o",
        finished("run-o", RunOutcome::Interrupted, true),
    );
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    work_ledger::with(&host, |l| {
        assert!(l.entries.is_empty());
        assert!(l.stopped_until(&b, "old work", now).is_none());
        assert!(l.card_cursor.is_some());
    });
    host.shutdown().await;
}

#[test]
fn a_new_run_searches_for_its_report_from_scratch() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "w", "t1", T0);
    let run = |id: &str| work_ledger::RunWatch {
        run_id: id.into(),
        started_at_ms: Some(T0),
        start_exact: true,
        until_ms: None,
    };
    assert!(l.set_run(&thread("t1"), run("r1")));
    l.set_report_checked(&thread("t1"), 500);
    assert!(!l.set_run(&thread("t1"), run("r1")));
    assert_eq!(
        l.entry_for_thread(&thread("t1"))
            .unwrap()
            .report_checked_seq,
        500
    );
    assert!(l.set_run(&thread("t1"), run("r2")));
    assert_eq!(
        l.entry_for_thread(&thread("t1"))
            .unwrap()
            .report_checked_seq,
        0
    );
}

/// `n` filler lines on `thread`'s log (a long run).
fn filler(host: &Host, thread: &ThreadId, n: usize) {
    let lines = (0..n)
        .map(|i| {
            LogEvent::UserNotified(goat2_contracts::UserNotified {
                work: None,
                stall: None,
                webhook: None,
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

#[tokio::test]
async fn a_coalesced_card_still_shows_the_runs_behind_it() {
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    // An untracked worker's whole run arrives as one idle card.
    let (b, _, idle) = worker(&host, "Backfill");
    whole_run(
        &host,
        &idle.id,
        "run-a",
        finished("run-a", RunOutcome::Interrupted, true),
    );
    watchdog::observe(&host, &host.store().card(&idle.id).unwrap(), now);
    assert!(work_ledger::with(&host, |l| l
        .stopped_until(&b, "backfill", now)
        .is_some()));

    // A tracked worker's next run hides the person's stop of the run before.
    let (_, _, busy) = worker(&host, "Resync");
    watchdog::observe(&host, &running_since_now(&busy, "run-1"), now);
    tick_ms().await;
    whole_run(
        &host,
        &busy.id,
        "run-1",
        finished("run-1", RunOutcome::Interrupted, true),
    );
    started_line(&host, &busy.id, "run-2");
    let next = running_since_now(&busy, "run-2");
    assert!(
        watchdog::observe(&host, &next, now + 1),
        "STOPPED_AGAIN advisory"
    );
    work_ledger::with(&host, |l| {
        assert!(l.stopped_until(&b, "resync", now + 1).is_some());
        let e = l
            .entry_for_thread(&busy.id)
            .expect("the new run is tracked");
        assert_eq!(e.run.as_ref().map(|r| r.run_id.as_str()), Some("run-2"));
    });
    host.shutdown().await;
}

#[tokio::test]
async fn catch_up_replays_every_run_end_and_pages_back_to_a_long_runs_start() {
    use crate::api::OriginReportStatus::Completed;
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    // A registered worker: the person stopped one run, then a long run died unreported.
    let (b, bot_thread, reg) = worker(&host, "Long job");
    whole_run(
        &host,
        &reg.id,
        "run-a",
        finished("run-a", RunOutcome::Interrupted, true),
    );
    started_line(&host, &reg.id, "run-b");
    filler(&host, &reg.id, 450);
    host.append(
        &reg.id,
        vec![LogEvent::RunFinished(finished(
            "run-b",
            RunOutcome::Failed,
            false,
        ))],
    )
    .unwrap();
    // A launched worker: run 1 reported, then a long run 2 ended without a report of its own.
    let (_, launched_card) = launched(&host, "Long launch");
    let l_id = launched_card.id.clone();
    started_line(&host, &l_id, "run-1");
    child_report(&host, &bot_thread, &l_id, Completed, None).await;
    host.append(
        &l_id,
        vec![LogEvent::RunFinished(finished(
            "run-1",
            RunOutcome::Completed,
            false,
        ))],
    )
    .unwrap();
    tick_ms().await;
    started_line(&host, &l_id, "run-2");
    filler(&host, &l_id, 450);
    host.append(
        &l_id,
        vec![LogEvent::RunFinished(finished(
            "run-2",
            RunOutcome::Completed,
            false,
        ))],
    )
    .unwrap();

    watchdog::reconcile(&host, now + 1);
    work_ledger::with(&host, |l| {
        assert!(
            l.stopped_until(&b, "long job", now + 1).is_some(),
            "the earlier stop"
        );
        assert!(!l.catch_up_retry);
        for t in [&reg.id, &l_id] {
            let e = l.entry_for_thread(t).expect("unreported run tracked");
            assert_eq!(e.state, WorkState::Ended);
            assert!(
                e.run.as_ref().is_some_and(|r| r.started_at_ms.is_some()),
                "start found"
            );
        }
    });
    let alerts = watchdog::tick(&host, watchdog::now_ms() + 3 * MIN);
    assert_eq!(
        alerts
            .iter()
            .filter(|a| matches!(a, WatchdogAlert::SilentDeath { .. }))
            .count(),
        2,
        "{alerts:?}"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_held_cursor_waits_for_the_retry_and_a_reset_reconciles() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    let head = work_ledger::with(&host, |l| l.card_cursor).unwrap();
    // A failed catch-up holds the cursor until a reconcile succeeds.
    work_ledger::with(&host, |l| l.catch_up_retry = true);
    watchdog::seen(&host, head + 50, now);
    assert_eq!(work_ledger::with(&host, |l| l.card_cursor), Some(head));
    watchdog::tick(&host, now + 1);
    work_ledger::with(&host, |l| {
        assert!(!l.catch_up_retry);
        assert!(l.card_cursor.is_some());
    });

    // A Reset from the cards forwarder makes the live supervisor reconcile. Only a reconcile
    // clears catch_up_retry (seen() never does; the tick is 30 s away), so the flag shows it.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let reconciled = |host: &Host| work_ledger::with(host, |l| !l.catch_up_retry);
    work_ledger::with(&host, |l| l.catch_up_retry = true);
    watchdog::start_supervisor(&host);
    while !reconciled(&host) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "start-up reconcile ran"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core bot/work_ledger_tests.rs
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    work_ledger::with(&host, |l| l.catch_up_retry = true);
    let _ = host.card_sender().send(crate::api::CardUpdate::Reset(
        goat2_contracts::ResetReason::EpochChanged,
    ));
    while !reconciled(&host) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the reset reconciled"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core bot/work_ledger_tests.rs
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    host.shutdown().await;
}

#[tokio::test]
async fn one_idle_card_hiding_a_stopped_run_and_a_whole_run_after_it() {
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    let (b, _, card) = worker(&host, "Two runs");
    watchdog::observe(&host, &running_since_now(&card, "run-1"), now);
    tick_ms().await;
    // While the forwarder fell behind: the person stopped run 1, then run 2 ran and failed
    // without a report. One idle card arrives for all of it.
    whole_run(
        &host,
        &card.id,
        "run-1",
        finished("run-1", RunOutcome::Interrupted, true),
    );
    whole_run(
        &host,
        &card.id,
        "run-2",
        finished("run-2", RunOutcome::Failed, false),
    );
    let idle = host.store().card(&card.id).unwrap();
    assert!(idle.active_run_id.is_none());
    watchdog::observe(&host, &idle, now + 1);
    work_ledger::with(&host, |l| {
        assert!(
            l.stopped_until(&b, "two runs", now + 1).is_some(),
            "run 1's stop kept"
        );
        let e = l.entry_for_thread(&card.id).expect("run 2 is watched");
        assert_eq!(e.state, WorkState::Ended);
        assert_eq!(e.run.as_ref().map(|r| r.run_id.as_str()), Some("run-2"));
        assert!(l.run_end_seen(&card.id, "run-1") && l.run_end_seen(&card.id, "run-2"));
    });
    let alerts = watchdog::tick(&host, watchdog::now_ms() + 3 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::SilentDeath { thread_id, .. }] if thread_id == &card.id),
        "{alerts:?}"
    );
    host.shutdown().await;
}

#[test]
fn a_run_whose_start_is_gone_is_bounded_by_the_run_before_it() {
    use watchdog::{RunEnd, fill_starts};
    let end = |id: &str, at: i64| RunEnd {
        run_id: id.into(),
        at_ms: at,
        started_at_ms: None,
        by_person: false,
        start_exact: false,
        usage_limited: false,
        completed: true,
        handed_on: false,
        finished_seq: 0,
    };
    let mut ends = vec![end("r1", T0 + 10), end("r2", T0 + 20), end("r3", T0 + 30)];
    let starts = std::collections::HashMap::from([("r2".to_owned(), T0 + 15)]);
    fill_starts(&mut ends, &starts, T0);
    let got: Vec<Option<i64>> = ends.iter().map(|e| e.started_at_ms).collect();
    // r1: no start, nothing before it -> the window; r2: its own; r3: the end of r2.
    assert_eq!(got, [Some(T0), Some(T0 + 15), Some(T0 + 20)]);
}

#[test]
fn only_a_known_start_lets_a_timed_report_count() {
    use watchdog::{RunEnd, fill_starts};
    let mut ends = vec![RunEnd {
        run_id: "r1".into(),
        at_ms: T0 + 10,
        started_at_ms: None,
        by_person: false,
        start_exact: false,
        usage_limited: false,
        completed: true,
        handed_on: false,
        finished_seq: 0,
    }];
    fill_starts(&mut ends, &std::collections::HashMap::new(), T0);
    assert!(!ends[0].start_exact, "inferred");
    fill_starts(
        &mut ends,
        &std::collections::HashMap::from([("r1".to_owned(), T0 + 1)]),
        T0,
    );
    assert!(ends[0].start_exact);
}

#[tokio::test]
async fn an_inferred_start_takes_only_the_run_id_wake_as_the_report() {
    use crate::api::OriginReportStatus::Completed;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (bot_thread, card) = launched(&host, "Uncertain");
    child_report(&host, &bot_thread, &card.id, Completed, None).await;
    child_report(&host, &bot_thread, &card.id, Completed, Some("run-x")).await;
    let reports: Vec<goat2_contracts::InputAccepted> = host
        .store()
        .read_after(&bot_thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(a)
                if matches!(&a.from, InputSource::Child { thread_id } if thread_id == &card.id) =>
            {
                Some(a)
            }
            _ => None,
        })
        .collect();
    let [agent, wake] = &reports[..] else {
        panic!("two reports: {reports:?}");
    };
    let watch = |run: &str, exact: bool| work_ledger::RunWatch {
        run_id: run.into(),
        started_at_ms: Some(T0),
        start_exact: exact,
        until_ms: None,
    };
    assert!(watchdog::is_final_report(
        agent,
        Some(&watch("run-x", true)),
        Some(T0)
    ));
    assert!(
        !watchdog::is_final_report(agent, Some(&watch("run-x", false)), Some(T0)),
        "a timed report is not tied to a run whose start is a guess"
    );
    assert!(watchdog::is_final_report(
        wake,
        Some(&watch("run-x", false)),
        Some(T0)
    ));
    assert!(!watchdog::is_final_report(
        wake,
        Some(&watch("run-y", true)),
        Some(T0)
    ));
    // A report written once the worker's next run had started is that run's.
    let mut bounded = watch("run-x", true);
    bounded.until_ms = Some(T0 + 10);
    assert!(watchdog::is_final_report(
        agent,
        Some(&bounded),
        Some(T0 + 9)
    ));
    assert!(!watchdog::is_final_report(
        agent,
        Some(&bounded),
        Some(T0 + 10)
    ));
    assert!(
        watchdog::is_final_report(wake, Some(&bounded), Some(T0 + 99)),
        "run-id wake"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_failed_log_read_decides_nothing_until_a_retry_reads_it() {
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    let cursor = work_ledger::with(&host, |l| l.card_cursor);
    let (b, _, card) = worker(&host, "Flaky disk");
    watchdog::observe(&host, &running_since_now(&card, "run-1"), now);
    tick_ms().await;
    whole_run(
        &host,
        &card.id,
        "run-1",
        finished("run-1", RunOutcome::Interrupted, true),
    );
    whole_run(
        &host,
        &card.id,
        "run-2",
        finished("run-2", RunOutcome::Failed, false),
    );
    let idle = host.store().card(&card.id).unwrap();
    watchdog::FAIL_LOG_READS
        .lock()
        .unwrap()
        .insert(card.id.clone());
    let untouched = |host: &Host| {
        work_ledger::with(host, |l| {
            let e = l.entry_for_thread(&card.id).expect("still tracked");
            assert_eq!(e.state, WorkState::Running);
            assert_eq!(e.run.as_ref().map(|r| r.run_id.as_str()), Some("run-1"));
            assert!(!l.run_end_seen(&card.id, "run-1"));
            assert!(l.stopped_until(&b, "flaky disk", now + 1).is_none());
            assert!(l.catch_up_retry);
        });
    };
    // The live card, then a reconcile and a tick's retry: all fail to read, nothing decided.
    watchdog::observe(&host, &idle, now + 1);
    untouched(&host);
    watchdog::reconcile(&host, now + 2);
    untouched(&host);
    watchdog::tick(&host, now + 3);
    untouched(&host);
    assert_eq!(
        work_ledger::with(&host, |l| l.card_cursor),
        cursor,
        "cursor held"
    );
    // The log reads again: the next tick's retry replays both runs.
    watchdog::FAIL_LOG_READS.lock().unwrap().remove(&card.id);
    watchdog::tick(&host, now + 4);
    work_ledger::with(&host, |l| {
        assert!(!l.catch_up_retry);
        assert!(
            l.stopped_until(&b, "flaky disk", now + 4).is_some(),
            "run 1's stop"
        );
        let e = l.entry_for_thread(&card.id).expect("run 2 watched");
        assert_eq!(e.state, WorkState::Ended);
        assert_eq!(e.run.as_ref().map(|r| r.run_id.as_str()), Some("run-2"));
    });
    host.shutdown().await;
}

#[tokio::test]
async fn a_stopped_run_behind_an_ended_runs_idle_card_is_kept_live_and_on_reconcile() {
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    let mut cards = Vec::new();
    for title in ["Live path", "Reconcile path"] {
        let (b, _, card) = worker(&host, title);
        watchdog::observe(&host, &running_since_now(&card, "run-1"), now);
        tick_ms().await;
        // Run 1 ends without a report: watched as Ended during its grace.
        whole_run(
            &host,
            &card.id,
            "run-1",
            finished("run-1", RunOutcome::Failed, false),
        );
        watchdog::observe(&host, &host.store().card(&card.id).unwrap(), now + 1);
        let state = work_ledger::with(&host, |l| l.entry_for_thread(&card.id).map(|e| e.state));
        assert_eq!(state, Some(WorkState::Ended));
        // Inside the grace and a forwarder gap: run 2 starts and the person stops it.
        whole_run(
            &host,
            &card.id,
            "run-2",
            finished("run-2", RunOutcome::Interrupted, true),
        );
        cards.push((b, card));
    }
    let (b, live) = &cards[0];
    watchdog::observe(&host, &host.store().card(&live.id).unwrap(), now + 2);
    let (_, rec) = &cards[1];
    watchdog::reconcile(&host, now + 2);
    work_ledger::with(&host, |l| {
        for (key, card) in [("live path", live), ("reconcile path", rec)] {
            assert!(
                l.stopped_until(b, key, now + 2).is_some(),
                "{key}: run 2's stop"
            );
            assert!(l.run_end_seen(&card.id, "run-2"));
            let e = l.entry_for_thread(&card.id).expect("run 1 still waits");
            assert_eq!(e.state, WorkState::Ended);
        }
    });
    // Run 1's missing report is still reported.
    let alerts = watchdog::tick(&host, watchdog::now_ms() + 3 * MIN);
    assert_eq!(
        alerts
            .iter()
            .filter(|a| matches!(a, WatchdogAlert::SilentDeath { .. }))
            .count(),
        2,
        "{alerts:?}"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn each_run_waits_for_its_own_report() {
    use crate::api::OriginReportStatus::Completed;
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    let pending = |host: &Host, t: &ThreadId| {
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
    };
    // Two launched workers; run 1 of each ends without a report (watched during its grace).
    let (bot_thread, a) = launched(&host, "Reported later");
    let (_, b) = launched(&host, "Never reported");
    for card in [&a, &b] {
        watchdog::observe(&host, &running_since_now(card, "run-1"), now);
        tick_ms().await;
        whole_run(
            &host,
            &card.id,
            "run-1",
            finished("run-1", RunOutcome::Completed, false),
        );
        watchdog::observe(&host, &host.store().card(&card.id).unwrap(), now + 1);
        assert_eq!(pending(&host, &card.id), ["run-1"]);
        tick_ms().await;
    }
    // Inside the grace and a forwarder gap: A's run 2 runs and reports; B's run 2 runs and
    // does not. One idle card each.
    started_line(&host, &a.id, "run-2");
    child_report(&host, &bot_thread, &a.id, Completed, None).await;
    host.append(
        &a.id,
        vec![LogEvent::RunFinished(finished(
            "run-2",
            RunOutcome::Completed,
            false,
        ))],
    )
    .unwrap();
    whole_run(
        &host,
        &b.id,
        "run-2",
        finished("run-2", RunOutcome::Completed, false),
    );
    for card in [&a, &b] {
        watchdog::observe(&host, &host.store().card(&card.id).unwrap(), now + 2);
    }
    assert_eq!(
        pending(&host, &a.id),
        ["run-1"],
        "run 2's report is not run 1's"
    );
    assert_eq!(pending(&host, &b.id), ["run-1", "run-2"]);
    // A late report for B now: it is run 2's (written after run 2 started), not run 1's.
    child_report(&host, &bot_thread, &b.id, Completed, None).await;
    assert!(
        watchdog::tick(&host, now + 3).is_empty(),
        "inside the grace"
    );
    assert_eq!(pending(&host, &b.id), ["run-1"]);
    let alerts = watchdog::tick(&host, watchdog::now_ms() + 3 * MIN);
    let mut dead: Vec<ThreadId> = alerts
        .iter()
        .filter_map(|a| match a {
            WatchdogAlert::SilentDeath { thread_id, .. } => Some(thread_id.clone()),
            _ => None,
        })
        .collect();
    dead.sort();
    let mut want = vec![a.id.clone(), b.id.clone()];
    want.sort();
    assert_eq!(dead, want, "both run 1s: {alerts:?}");
    host.shutdown().await;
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

/// Blocker 1: a registered worker's run is settled by the `child.reported` line of that run
/// (`childRunId`), never by its absence from the bot's unreported list.
#[tokio::test]
async fn a_registered_workers_run_is_settled_only_by_its_own_child_reported_line() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();

    // Run 1 reports; run 2 does not. Run 1's line must not settle run 2.
    let (_, bot_thread, stale) = worker(&host, "Stale report");
    let run1 = running_since_now(&stale, "run-1");
    watchdog::observe(&host, &run1, now);
    child_reported(&host, &bot_thread, &stale.id, Some("run-1"));
    watchdog::observe(&host, &ended(&run1, LatestRunOutcome::Completed), now + 1);
    assert!(
        work_ledger::with(&host, |l| l.entry_for_thread(&stale.id).is_none()),
        "run 1 reported: done"
    );
    tick_ms().await;
    let run2 = running_since_now(&stale, "run-2");
    watchdog::observe(&host, &run2, now + 2);
    watchdog::observe(&host, &ended(&run2, LatestRunOutcome::Completed), now + 3);
    assert_eq!(
        pending_runs(&host, &stale.id),
        ["run-2"],
        "run 1's report is not run 2's"
    );

    // And the other way: run 2's line settles run 2 and leaves run 1 waiting.
    let (_, _, vice) = worker(&host, "Vice versa");
    let run1 = running_since_now(&vice, "run-1");
    watchdog::observe(&host, &run1, now);
    watchdog::observe(&host, &ended(&run1, LatestRunOutcome::Failed), now + 1);
    assert_eq!(pending_runs(&host, &vice.id), ["run-1"]);
    tick_ms().await;
    let run2 = running_since_now(&vice, "run-2");
    watchdog::observe(&host, &run2, now + 2);
    child_reported(&host, &bot_thread, &vice.id, Some("run-2"));
    watchdog::observe(&host, &ended(&run2, LatestRunOutcome::Completed), now + 3);
    assert!(
        watchdog::tick(&host, now + 4).is_empty(),
        "inside the grace"
    );
    assert_eq!(
        pending_runs(&host, &vice.id),
        ["run-1"],
        "run 2's report is not run 1's"
    );

    // The exact run's line settles its pending run, also when it lands inside the grace.
    let (_, _, exact) = worker(&host, "Exact report");
    let run1 = running_since_now(&exact, "run-1");
    watchdog::observe(&host, &run1, now);
    watchdog::observe(&host, &ended(&run1, LatestRunOutcome::Completed), now + 1);
    assert_eq!(pending_runs(&host, &exact.id), ["run-1"]);
    child_reported(&host, &bot_thread, &exact.id, Some("run-1"));
    assert!(watchdog::tick(&host, now + 4).is_empty());
    assert!(pending_runs(&host, &exact.id).is_empty(), "settled");

    let alerts = watchdog::tick(&host, now + 3 * MIN);
    let mut want = vec![stale.id.clone(), vice.id.clone()];
    want.sort();
    assert_eq!(silent_deaths(&alerts), want, "{alerts:?}");
    host.shutdown().await;
}

/// Blocker 2: a catch-up judges every unreported run of the gap, each bounded by the next
/// run's start; a newer run (ended and reported, or running now) does not hide an older one.
#[tokio::test]
async fn catch_up_judges_each_unreported_run_of_a_gap() {
    use crate::api::OriginReportStatus::Completed;
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);

    // Unseen: run 1 dies unreported, run 2 runs and reports. One idle card.
    let (bot_thread, idle) = launched(&host, "Idle gap");
    whole_run(
        &host,
        &idle.id,
        "run-1",
        finished("run-1", RunOutcome::Failed, false),
    );
    tick_ms().await;
    whole_run(
        &host,
        &idle.id,
        "run-2",
        finished("run-2", RunOutcome::Completed, false),
    );
    child_report(&host, &bot_thread, &idle.id, Completed, Some("run-2")).await;
    watchdog::observe(&host, &host.store().card(&idle.id).unwrap(), now + 1);
    assert_eq!(
        pending_runs(&host, &idle.id),
        ["run-1"],
        "run 2's report does not hide run 1"
    );

    // A tracked worker: run 1 dies unreported and run 2 is running when its card arrives.
    let (_, busy) = launched(&host, "Active gap");
    watchdog::observe(&host, &running_since_now(&busy, "run-1"), now);
    tick_ms().await;
    whole_run(
        &host,
        &busy.id,
        "run-1",
        finished("run-1", RunOutcome::Failed, false),
    );
    tick_ms().await;
    started_line(&host, &busy.id, "run-2");
    watchdog::observe(&host, &running_since_now(&busy, "run-2"), now + 1);
    assert_eq!(
        pending_runs(&host, &busy.id),
        ["run-1"],
        "the running run 2 does not hide run 1"
    );
    work_ledger::with(&host, |l| {
        let e = l.entry_for_thread(&busy.id).expect("run 2 holds the lane");
        assert_eq!(e.state, WorkState::Running);
        assert_eq!(e.run.as_ref().map(|r| r.run_id.as_str()), Some("run-2"));
    });

    let alerts = watchdog::tick(&host, watchdog::now_ms() + 3 * MIN);
    let mut want = vec![idle.id.clone(), busy.id.clone()];
    want.sort();
    assert_eq!(silent_deaths(&alerts), want, "{alerts:?}");
    host.shutdown().await;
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

/// Blocker 3: with the switch on, a bot's production `task.create` goes through its work ledger
/// (lanes held and freed, maxLanes FIFO, JOINED_NOTE, STOPPED_AGAIN, fan-out pause, keyed
/// retries); with it off nothing changes.
#[tokio::test]
async fn a_bots_task_create_goes_through_its_work_ledger_only_with_the_switch() {
    use crate::api::McpHost;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let main = host.bots_snapshot()[0].clone();
    let b = main.bot_id.clone();
    let bot_thread = main.session_thread_id.clone();
    let caller = bot_caller(&host, &bot_thread);
    let cwd = dir.path().display().to_string();
    let args = |title: &str, key: &str| -> crate::api::TaskCreateArgs {
        serde_json::from_value(serde_json::json!({
            "task": format!("do {title}"), "title": title, "cwd": cwd, "clientRequestId": key
        }))
        .unwrap()
    };
    let children = |host: &Host| {
        host.store()
            .cards()
            .iter()
            .filter(|c| c.parent.as_ref().is_some_and(|p| p.thread_id == bot_thread))
            .count()
    };
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 1));

    // Switch off: the ledger is not involved, its lane limit is not enforced.
    for (title, key) in [("Off one", "off-1"), ("Off two", "off-2")] {
        let out = ok_value(host.mcp().task_create(&caller, args(title, key)).await);
        assert!(out["taskId"].is_string(), "{out}");
    }
    work_ledger::with(&host, |l| assert!(l.entries.is_empty()));

    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    // Start: the lane is held by the child.
    let first = ok_value(
        host.mcp()
            .task_create(&caller, args("Lane A", "key-a"))
            .await,
    );
    let a = ThreadId::new(first["taskId"].as_str().expect("started"));
    work_ledger::with(&host, |l| {
        let e = l.entry_for_thread(&a).expect("bound to its child");
        assert_eq!(
            (e.state, e.work_key.as_str()),
            (WorkState::Running, "lane a")
        );
        assert_eq!(l.running(&b), 1);
    });
    // The child's cards from before its first run (created, task accepted) end nothing.
    let mut before_run = host.store().card(&a).unwrap();
    before_run.active_run_id = None;
    before_run.active_run_started_at = None;
    watchdog::observe(&host, &before_run, watchdog::now_ms());
    work_ledger::with(&host, |l| {
        assert_eq!(
            l.entry_for_thread(&a).map(|e| e.state),
            Some(WorkState::Running),
            "the lane stays held"
        );
    });
    // Past the stall window, a worker that accepted its task keeps its lane.
    watchdog::tick(&host, watchdog::now_ms() + 20 * MIN);
    work_ledger::with(&host, |l| assert!(l.entry_for_thread(&a).is_some()));
    // A keyed retry finds the same child and reserves nothing.
    let again = ok_value(
        host.mcp()
            .task_create(&caller, args("Lane A", "key-a"))
            .await,
    );
    assert_eq!(again["taskId"], first["taskId"]);
    work_ledger::with(&host, |l| assert_eq!(l.entries.len(), 1));

    // Every lane busy: queued, nothing made; its retry gets the same answer.
    let made = children(&host);
    for _ in 0..2 {
        let queued = ok_value(
            host.mcp()
                .task_create(&caller, args("Lane B", "key-b"))
                .await,
        );
        assert_eq!(queued["admission"], "QUEUED", "{queued}");
        assert_eq!(queued["position"], 1);
    }
    assert_eq!(children(&host), made);
    work_ledger::with(&host, |l| assert_eq!(l.queued(&b).len(), 1));

    // The same work under another call: JOINED_NOTE to the worker that runs it.
    let joined = ok_value(
        host.mcp()
            .task_create(&caller, args("lane  A", "key-a2"))
            .await,
    );
    assert_eq!(joined["admission"], "JOINED_NOTE", "{joined}");
    assert_eq!(joined["existingThreadId"], a.as_str());
    assert_eq!(children(&host), made);

    // The person stops lane A: STOPPED_AGAIN for a day, and lane B gets the lane.
    work_ledger::stop(&host, &b, "Lane A", watchdog::now_ms()).unwrap();
    let stopped = host
        .mcp()
        .task_create(&caller, args("Lane A", "key-a3"))
        .await;
    assert_eq!(error_reason(stopped), "stopped_again");
    assert_eq!(children(&host), made);
    // The promoted piece starts on the bot's next call for it.
    let promoted = ok_value(
        host.mcp()
            .task_create(&caller, args("Lane B", "key-b2"))
            .await,
    );
    let lane_b = ThreadId::new(promoted["taskId"].as_str().expect("started"));
    work_ledger::with(&host, |l| {
        assert_eq!(
            l.entry_for_thread(&lane_b).map(|e| e.state),
            Some(WorkState::Running)
        );
        assert!(l.queued(&b).is_empty());
        assert_eq!(l.running(&b), 1);
    });

    // A start that fails after its admission (the parent's child budget is full) frees its lane.
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 2));
    let held: Vec<_> = std::iter::from_fn(|| host.reserve_child(&bot_thread)).collect();
    let refused = host
        .mcp()
        .task_create(&caller, args("Lane C", "key-c"))
        .await;
    assert_eq!(error_reason(refused), "child_budget");
    drop(held);
    work_ledger::with(&host, |l| {
        assert_eq!(l.running(&b), 1, "lane C's lane was freed");
        assert!(!l.entries.iter().any(|e| e.work_key == "lane c"));
    });

    // Runaway fan-out: automatic delegation is paused.
    work_ledger::with(&host, |l| l.config.fanout_limit = 1);
    let paused = host
        .mcp()
        .task_create(&caller, args("Lane D", "key-d"))
        .await;
    assert_eq!(error_reason(paused), "fanout_paused");
    assert!(!work_ledger::with(&host, |l| l
        .entries
        .iter()
        .any(|e| e.work_key == "lane d")));

    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

#[test]
fn a_retry_gets_its_first_decision_and_a_promoted_piece_is_claimed_once() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    let keyed = |key: &str, id: &str| WorkRequest {
        request_id: Some(id.into()),
        ..req("b", key, WorkOrigin::Bot)
    };
    assert!(matches!(
        l.request(keyed("one", "r1"), T0),
        Admission::Start { .. }
    ));
    // A retry of the in-flight start: Start again, nothing new reserved.
    assert!(matches!(
        l.request(keyed("one", "r1"), T0 + 1),
        Admission::Start { .. }
    ));
    assert_eq!(l.entries.len(), 1);
    // Another call for it while the start is under way joins it.
    assert_eq!(
        l.request(keyed("one", "r1b"), T0 + 2),
        Admission::JoinedNote {
            existing_thread_id: None
        }
    );
    assert_eq!(
        l.request(keyed("two", "r2"), T0 + 3),
        Admission::Queued { position: 1 }
    );
    assert_eq!(
        l.request(keyed("two", "r2"), T0 + 4),
        Admission::Queued { position: 1 },
        "a queued retry keeps its place"
    );
    assert_eq!(l.entries.len(), 2);
    // Its worker exists: a retry is told where it runs.
    assert!(l.bind_request(&bot("b"), "r1", &thread("t1"), T0 + 5));
    assert_eq!(
        l.request(keyed("one", "r1"), T0 + 6),
        Admission::JoinedNote {
            existing_thread_id: Some(thread("t1"))
        }
    );
    // The worker ends: "two" is promoted; one call claims it, the next joins it.
    let p = l.ended(&thread("t1"), true, T0 + 7).expect("promoted");
    assert_eq!(p.work_key, "two");
    assert!(matches!(
        l.request(keyed("two", "r3"), T0 + 8),
        Admission::Start { .. }
    ));
    assert_eq!(
        l.request(keyed("two", "r4"), T0 + 9),
        Admission::JoinedNote {
            existing_thread_id: None
        }
    );
    // A start that never produced its worker within the stall window is presumed lost.
    assert!(matches!(
        l.request(keyed("two", "r5"), T0 + 8 + l.config.stall_ms),
        Admission::Start { .. }
    ));
    // The lost start's late failure frees nothing it no longer holds.
    assert_eq!(l.abandon_request(&bot("b"), "r3", T0 + HOUR), None);
    assert_eq!(l.running(&bot("b")), 1);
    assert!(l.abandon_request(&bot("b"), "r5", T0 + HOUR).is_none());
    assert_eq!(l.running(&bot("b")), 0, "r5's lane freed");
}

// --- Review round 1 (P1s) -------------------------------------------------------------------

/// R1 P1-1 / R2 P1: a worker's lane is freed only with proof its task can no longer arrive. A
/// start under way keeps it (the supervisor never releases a starting worker); a call that went
/// away with the task queued for the worker keeps it until the worker's queue drained (here the
/// task is accepted, so the worker keeps it); a call cancelled before its task went frees it at
/// once; a worker no start is under way for (as after a restart) is freed by the supervisor
/// once the stall window shows it never got a task.
#[tokio::test]
async fn a_lane_is_freed_only_once_the_workers_task_can_no_longer_arrive() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let now = watchdog::now_ms();
    let (b, bot_thread, slow) = worker(&host, "Slow start");
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 1));
    let state = |t: &ThreadId| work_ledger::with(&host, |l| l.entry_for_thread(t).map(|e| e.state));
    let admit = |title: &str, key: &str| {
        work_ledger::admit_child_start(&host, &bot_thread, title, "do it", Some(key))
    };

    // 1. A start suspended after its worker was made (before its task went): held past the
    //    stall window.
    let mut hold = admit("Slow start", "k1").unwrap().expect("a lane");
    hold.bind(&slow.id);
    let Err(queued) = admit("Next", "k2") else {
        panic!("the only lane is held");
    };
    assert_eq!(ok_value(*queued)["admission"], "QUEUED");
    watchdog::tick(&host, now + 21 * MIN);
    assert_eq!(
        state(&slow.id),
        Some(WorkState::Running),
        "a start under way"
    );

    // 2. Its task is queued for the worker, then the call goes away before the answer.
    hold.sending();
    let (tx, _answer) = tokio::sync::oneshot::channel();
    let task = crate::core::actor::NewInput {
        context_records: Vec::new(),
        caller_run: None,
        from: InputSource::System,
        created_by: None,
        sender_thread_id: Some(bot_thread.clone()),
        creation_source: None,
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        text: "do it".into(),
        attachments: Vec::new(),
        mode: None,
        client_request_id: format!("mcp:{}:start", slow.id),
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    assert!(host.send(&slow.id, crate::core::actor::Msg::Input(task, tx)));
    drop(hold);
    assert_eq!(
        state(&slow.id),
        Some(WorkState::Running),
        "outcome unknown: held"
    );
    // Bounded wait for the worker's queue to drain (the hold's settle task).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while work_ledger::starting(&host, &slow.id) {
        assert!(
            std::time::Instant::now() < deadline,
            "the start never settled"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core bot/work_ledger_tests.rs
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(host.store().fold(&slow.id).unwrap().counters.inputs > 0);
    watchdog::tick(&host, now + 40 * MIN);
    assert_eq!(
        state(&slow.id),
        Some(WorkState::Running),
        "the task arrived: the worker keeps its lane"
    );

    // 3. A call cancelled before its task went frees the lane at once.
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 2));
    let (_, _, cancelled) = worker(&host, "Cancelled start");
    let mut hold = admit("Cancelled start", "k3").unwrap().expect("a lane");
    hold.bind(&cancelled.id);
    drop(hold);
    assert_eq!(state(&cancelled.id), None, "nothing can reach it: freed");
    assert!(!work_ledger::starting(&host, &cancelled.id));

    // 4. A worker with no start under way (its start died with an earlier process) that never
    //    got a task: the supervisor frees it past the stall window.
    //    (The freed lane of step 3 went to the queued "Next": a third lane for this one.)
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 3));
    let (_, _, orphan) = worker(&host, "Orphan start");
    let mut hold = admit("Orphan start", "k4").unwrap().expect("a lane");
    hold.bind(&orphan.id);
    std::mem::forget(hold);
    host.bot_services().work.lock().unwrap().starting.clear();
    let later = watchdog::now_ms();
    watchdog::tick(&host, later + MIN);
    assert_eq!(
        state(&orphan.id),
        Some(WorkState::Running),
        "inside the stall window"
    );
    watchdog::tick(&host, later + 21 * MIN);
    assert_eq!(state(&orphan.id), None, "never got a task: freed");
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

/// R1 P1-2: a keyed retry that finds its child made but without its task sends the task only
/// once the child holds a lane of the bot's ledger.
#[tokio::test]
async fn a_keyed_replay_of_a_child_without_its_task_takes_a_lane_first() {
    use crate::api::McpHost;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let main = host.bots_snapshot()[0].clone();
    let b = main.bot_id.clone();
    let bot_thread = main.session_thread_id.clone();
    let caller = bot_caller(&host, &bot_thread);
    let cwd = dir.path().display().to_string();
    let args = |title: &str, key: &str| -> crate::api::TaskCreateArgs {
        serde_json::from_value(serde_json::json!({
            "task": format!("do {title}"), "title": title, "cwd": cwd, "clientRequestId": key
        }))
        .unwrap()
    };
    let inputs = |host: &Host, t: &ThreadId| host.store().fold(t).map(|f| f.counters.inputs);
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 1));
    let busy = ok_value(
        host.mcp()
            .task_create(&caller, args("Busy", "key-busy"))
            .await,
    );
    let busy = ThreadId::new(busy["taskId"].as_str().expect("started"));

    // An earlier call made its child, then went away before the task was sent (no lane held).
    let replay = ThreadId::new(format!(
        "thr_{}",
        crate::util::stable_id(&[bot_thread.as_str(), "thread.start", "key-r"])
    ));
    crate::core::commands::create_thread(
        &host,
        Some(replay.clone()),
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            title: "Replay".into(),
            bot_id: None,
            parent: Some(ParentRef {
                thread_id: bot_thread.clone(),
                by_item_id: ItemId::new("item-replay"),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine(),
        },
    )
    .unwrap();
    let out = ok_value(
        host.mcp()
            .task_create(&caller, args("Replay", "key-r"))
            .await,
    );
    assert_eq!(out["admission"], "QUEUED", "{out}");
    assert_eq!(
        inputs(&host, &replay),
        Some(0),
        "no task sent past the lane limit"
    );

    // A lane frees: the same call again sends the task, and the child holds the lane.
    work_ledger::with(&host, |l| {
        l.ended(&busy, true, watchdog::now_ms());
    });
    let out = ok_value(
        host.mcp()
            .task_create(&caller, args("Replay", "key-r"))
            .await,
    );
    assert_eq!(out["deduplicated"], true, "{out}");
    assert_eq!(inputs(&host, &replay), Some(1));
    work_ledger::with(&host, |l| {
        assert_eq!(
            l.entry_for_thread(&replay).map(|e| e.state),
            Some(WorkState::Running)
        );
        assert_eq!(l.running(&b), 1);
    });
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

/// R1 P1-3: a person stop of an earlier run, caught up after the worker started its next run,
/// blocks the work (and the bot is told) but does not free the lane the running worker holds.
#[tokio::test]
async fn an_earlier_person_stop_does_not_free_the_lane_of_a_worker_that_runs_again() {
    use goat2_contracts::RunOutcome;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    let (b, _, card) = worker(&host, "Rerun after stop");
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 1));
    watchdog::observe(&host, &running_since_now(&card, "run-1"), now);
    let other = WorkRequest {
        bot_id: b.clone(),
        work_key: "Other".into(),
        target_machine: None,
        task: "do other".into(),
        origin: WorkOrigin::Bot,
        resume: false,
        request_id: None,
        remote: false,
    };
    assert_eq!(
        work_ledger::admit(&host, other, now).unwrap(),
        Admission::Queued { position: 1 }
    );
    tick_ms().await;
    // Unseen: the person stops run 1, then the worker starts run 2.
    whole_run(
        &host,
        &card.id,
        "run-1",
        finished("run-1", RunOutcome::Interrupted, true),
    );
    tick_ms().await;
    started_line(&host, &card.id, "run-2");
    assert!(
        watchdog::observe(&host, &running_since_now(&card, "run-2"), now + 1),
        "STOPPED_AGAIN notice queued"
    );
    work_ledger::with(&host, |l| {
        assert!(l.stopped_until(&b, "rerun after stop", now + 1).is_some());
        assert_eq!(l.running(&b), 1, "one lane, still the worker's");
        assert_eq!(l.queued(&b).len(), 1, "nothing promoted");
        let e = l.entry_for_thread(&card.id).expect("tracked");
        assert_eq!(e.run.as_ref().map(|r| r.run_id.as_str()), Some("run-2"));
        assert!(l.outbox.iter().any(
            |o| matches!(&o.notice, Notice::StoppedAgain { thread_id, .. } if thread_id == &card.id)
        ));
    });
    host.shutdown().await;
}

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

/// (a) Work sent to another machine holds a lane like local work; only its peer's result frees
/// it. Progress keeps it, a report of another correlation changes nothing, and a worker seen
/// here under the same title does not take its lane.
#[test]
fn remote_work_holds_its_lane_until_its_peers_result() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    let b = bot("b");
    let worker = thread("thr_on_peer_b");
    assert_eq!(
        l.request(remote_req("Remote one", "r1"), T0),
        start_key("Remote one")
    );
    assert!(l.remote_sending(&b, "r1", "corr-1").unwrap());
    assert!(l.remote_started(&b, "r1", "corr-1", Some(&worker), T0 + 1));
    assert_eq!(
        l.request(remote_req("Remote two", "r2"), T0 + 2),
        Admission::Queued { position: 1 }
    );
    assert_eq!(l.remote_host_of(&worker).as_deref(), Some("peer-b"));

    assert_eq!(l.remote_report("corr-other", &worker, true, T0 + 3), None);
    assert_eq!(
        l.remote_report("corr-1", &worker, false, T0 + 10 * MIN),
        Some(RemoteSettled::Alive)
    );
    assert_eq!(l.running(&b), 1, "progress is not a result");

    let Some(RemoteSettled::Done(Some(p))) =
        l.remote_report("corr-1", &worker, true, T0 + 20 * MIN)
    else {
        panic!("the result frees the lane for the queued piece");
    };
    assert_eq!(p.work_key, "remote two");
    assert_eq!(p.target_machine.as_deref(), Some("peer-b"));
    assert!(l.entry_for_thread(&worker).is_none());
    assert_eq!(
        l.remote_report("corr-1", &worker, true, T0 + 21 * MIN),
        None
    );
    let text = watchdog::bot_text(&Notice::Promoted { promotion: p }).unwrap();
    assert!(text.contains(r#"host "peer-b""#), "{text}");

    // The promoted remote piece waits for the bot's call: a local worker with its title is new
    // work, not the remote piece's start.
    let local = thread("thr_local");
    assert!(matches!(
        l.observe_worker(&b, "Remote two", &local, None, T0 + 22 * MIN),
        Observed::New { .. }
    ));
    let promoted = l.entries.iter().find(|e| e.remote.is_some()).unwrap();
    assert_eq!(
        (promoted.state, promoted.thread_id.as_ref()),
        (WorkState::Running, None)
    );
}

/// (b) A remote start that never happened frees its lane at once: refused before its frame left,
/// or refused by the peer. A frame whose answer was lost may have started the work, so a later
/// refusal of a retry keeps the lane until that frame's report.
#[test]
fn a_remote_launch_that_never_started_frees_its_lane_at_once() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    let b = bot("b");
    assert_eq!(
        l.request(remote_req("Remote one", "r1"), T0),
        start_key("Remote one")
    );
    assert_eq!(
        l.request(remote_req("Remote two", "r2"), T0),
        Admission::Queued { position: 1 }
    );
    let p = l
        .abandon_remote(&b, "r1", None, true, T0 + 1)
        .expect("lane freed");
    assert_eq!(p.work_key, "remote two");

    // The promoted piece, claimed by the bot's next call, is refused by the peer.
    assert_eq!(
        l.request(remote_req("Remote two", "r2b"), T0 + 2),
        start_key("Remote two")
    );
    assert!(l.remote_sending(&b, "r2b", "corr-2").unwrap());
    assert_eq!(
        l.abandon_remote(&b, "r2b", Some("corr-2"), true, T0 + 3),
        None
    );
    assert_eq!(l.running(&b), 0, "refused by the peer: freed");
    assert!(l.entries.is_empty());

    // Lost answer, then a retry the peer refuses: the first frame may run, the lane stays.
    assert_eq!(
        l.request(remote_req("Remote three", "r3"), T0 + 4),
        start_key("Remote three")
    );
    assert!(l.remote_sending(&b, "r3", "corr-3").unwrap());
    assert_eq!(
        l.request(remote_req("Remote three", "r3"), T0 + 5),
        start_key("Remote three")
    );
    assert!(l.remote_sending(&b, "r3", "corr-4").unwrap());
    assert_eq!(
        l.abandon_remote(&b, "r3", Some("corr-4"), true, T0 + 6),
        None
    );
    assert_eq!(l.running(&b), 1, "corr-3 may have started it");
    assert_eq!(
        l.remote_report("corr-3", &thread("thr_b3"), true, T0 + 7),
        Some(RemoteSettled::Done(None))
    );
    assert_eq!(l.running(&b), 0);
}

/// Review R1 P1 (Wave 6): a remote worker waiting on a person (its peer reported needs_input) is
/// not "silent": the 4-hour silence bound does not free its lane while the question is open.
/// The answer (any later report) brings the silence bound back; a peer that never comes back
/// still frees the lane after the longer waiting bound (DEFAULT_REMOTE_WAIT_MS).
#[tokio::test]
async fn a_remote_worker_waiting_on_a_person_keeps_its_lane_past_the_silence_bound() {
    use crate::api::OriginReportStatus;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let b = bot("b");
    let now = watchdog::now_ms();
    let (silence, wait) = work_ledger::with(&host, |l| {
        for (key, request, corr, worker) in [
            ("Asks", "r1", "corr-1", "thr_asks"),
            ("Waits long", "r2", "corr-2", "thr_waits"),
        ] {
            l.request(remote_req(key, request), now);
            l.remote_sending(&b, request, corr).unwrap();
            l.remote_started(&b, request, corr, Some(&thread(worker)), now);
        }
        (l.config.remote_silence_ms, l.config.remote_wait_ms)
    });
    assert!(wait > silence);
    for (corr, worker) in [("corr-1", "thr_asks"), ("corr-2", "thr_waits")] {
        work_ledger::remote_reported(&host, corr, &thread(worker), OriginReportStatus::NeedsInput);
    }
    let alerts = watchdog::tick(&host, now + silence + HOUR);
    assert!(
        alerts.is_empty(),
        "waiting on a person is not silence: {alerts:?}"
    );
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 2, "both lanes held"));

    // Progress while its question may still be open does not end the wait (the peer sends no
    // "answered" report, review R2): the lane stays on the waiting bound. Its result frees it.
    work_ledger::remote_reported(
        &host,
        "corr-1",
        &thread("thr_asks"),
        OriginReportStatus::Progress,
    );
    let heard = work_ledger::with(&host, |l| {
        l.entry_for_thread(&thread("thr_asks"))
            .unwrap()
            .last_progress_at_ms
    });
    let alerts = watchdog::tick(&host, heard + silence + HOUR);
    assert!(alerts.is_empty(), "progress is not the answer: {alerts:?}");
    work_ledger::remote_reported(
        &host,
        "corr-1",
        &thread("thr_asks"),
        OriginReportStatus::Completed,
    );
    work_ledger::with(&host, |l| {
        assert_eq!(l.running(&b), 1, "its result freed its lane")
    });

    // A peer that never comes back after its question: freed after the waiting bound.
    assert!(watchdog::tick(&host, now + wait - MIN).is_empty());
    let alerts = watchdog::tick(&host, now + wait + MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::RemoteSilent { thread_id: Some(t), waiting_on_person: true, .. }] if t == &thread("thr_waits")),
        "{alerts:?}"
    );
    let text = watchdog::bot_text(&Notice::Alert {
        alert: alerts[0].clone(),
    })
    .unwrap();
    assert!(
        text.contains("waiting on a person")
            && text.contains("before starting the same work again"),
        "{text}"
    );
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 0));
    host.shutdown().await;
}

/// (c) A peer that never answers again cannot hold a lane forever: after remote_silence_ms
/// (default 4 h) with no report the lane is freed, the bot told once and the queue promoted.
/// Any report restarts the clock; a remote worker is never called stalled (its card is not here).
#[test]
fn silent_remote_work_gives_its_lane_back_after_the_silence_bound() {
    let dir = tempfile::tempdir().unwrap();
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    assert_eq!(l.config.remote_silence_ms, 4 * HOUR);
    let silence = l.config.remote_silence_ms;
    let b = bot("b");
    let worker = thread("thr_quiet");
    assert_eq!(l.request(remote_req("Quiet", "r1"), T0), start_key("Quiet"));
    l.remote_sending(&b, "r1", "corr-1").unwrap();
    l.remote_started(&b, "r1", "corr-1", Some(&worker), T0);
    assert_eq!(
        l.request(remote_req("Next", "r2"), T0),
        Admission::Queued { position: 1 }
    );

    assert!(scan(&mut l, T0 + 30 * MIN).is_empty(), "never STALLED");
    assert!(scan(&mut l, T0 + silence - 1).is_empty());
    assert_eq!(
        l.remote_report("corr-1", &worker, false, T0 + 2 * HOUR),
        Some(RemoteSettled::Alive)
    );
    assert!(scan(&mut l, T0 + 2 * HOUR + silence - 1).is_empty());

    // Stored and read back: the clock and the bound survive a restart.
    let file = dir.path().join("ledger.json");
    l.save(&file).unwrap();
    let mut l = WorkLedger::load(&file).unwrap();
    let due = T0 + 2 * HOUR + silence;
    let alerts = scan(&mut l, due);
    assert_eq!(
        alerts,
        [WatchdogAlert::RemoteSilent {
            bot_id: b.clone(),
            work_key: "quiet".into(),
            seq: 1,
            host: "peer-b".into(),
            thread_id: Some(worker.clone()),
            sent: true,
            last_heard_at_ms: T0 + 2 * HOUR,
            waiting_on_person: false,
        }]
    );
    let text = watchdog::bot_text(&Notice::Alert {
        alert: alerts[0].clone(),
    })
    .unwrap();
    assert!(
        text.contains("REMOTE_SILENT") && text.contains("thread.status"),
        "{text}"
    );
    assert!(l.entry_for_thread(&worker).is_none());
    assert_eq!(l.running(&b), 1, "the queued piece took the lane");
    assert!(
        l.outbox.iter().any(|o| matches!(
            &o.notice,
            Notice::Promoted { promotion } if promotion.work_key == "next"
        )),
        "{:?}",
        l.outbox
    );
    assert!(scan(&mut l, due + 1).is_empty(), "reported once");
    assert_eq!(l.remote_report("corr-1", &worker, true, due + 2), None);

    // The promoted piece the bot never started is reclaimed the same way.
    let unused = scan(&mut l, due + silence);
    assert!(
        matches!(
            unused.as_slice(),
            [WatchdogAlert::RemoteSilent {
                sent: false,
                thread_id: None,
                ..
            }]
        ),
        "{unused:?}"
    );
    assert_eq!(l.running(&b), 0);
}

/// (d) GOAT2_BOT_WATCHDOG is on by default; only an explicit 0 / false / off / no turns it off.
#[test]
fn the_watchdog_is_on_unless_explicitly_turned_off() {
    for (value, on) in [
        (None, true),
        (Some("1"), true),
        (Some("true"), true),
        (Some(""), true),
        (Some("0"), false),
        (Some("false"), false),
        (Some("FALSE"), false),
        (Some(" off "), false),
        (Some("No"), false),
    ] {
        assert_eq!(watchdog::switch_on(value), on, "{value:?}");
    }
}

/// On the host: a bot's remote lane is settled by the launch (nothing sent or refused: freed;
/// sent with no answer: held), then by the peer's reports; reconcile and tick never treat the
/// missing local card of a remote worker as a deleted or unstarted thread.
#[tokio::test]
async fn a_remote_lane_is_settled_by_the_launch_and_then_by_the_peers_reports() {
    use crate::api::OriginReportStatus;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let main = host.bots_snapshot()[0].clone();
    let b = main.bot_id.clone();
    let bot_thread = main.session_thread_id.clone();
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 1));
    let admit = |title: &str, key: &str| {
        work_ledger::admit_remote_start(&host, &bot_thread, title, "do it", Some(key), "peer-b")
    };

    // Dropped before its frame left (a refused handshake): nothing held.
    drop(admit("Remote one", "k1").unwrap().expect("admitted"));
    work_ledger::with(&host, |l| assert!(l.entries.is_empty()));

    // Sent, no answer: held, and the next piece queues.
    let mut lane = admit("Remote one", "k2").unwrap().expect("admitted");
    lane.sending("corr-2").unwrap();
    drop(lane);
    let queued = ok_value(*admit("Remote two", "k3").err().expect("queued"));
    assert_eq!(queued["admission"], "QUEUED", "{queued}");
    assert!(
        queued["next"]
            .as_str()
            .unwrap()
            .contains(r#"host "peer-b""#),
        "{queued}"
    );
    let now = watchdog::now_ms();
    watchdog::reconcile(&host, now);
    watchdog::tick(&host, now + 20 * MIN);
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 1, "still held"));

    // The peer's result (the report hook) frees the lane for the queued piece.
    work_ledger::remote_reported(
        &host,
        "corr-2",
        &thread("thr_on_b"),
        OriginReportStatus::Completed,
    );
    work_ledger::with(&host, |l| {
        let e = l
            .entries
            .iter()
            .find(|e| e.state == WorkState::Running)
            .unwrap();
        assert_eq!(e.work_key, "remote two", "promoted");
    });

    // The promoted piece's launch is refused by the peer: freed at once.
    let mut lane = admit("Remote two", "k4")
        .unwrap()
        .expect("claims the promoted lane");
    lane.sending("corr-4").unwrap();
    lane.failed();
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 0));

    // Started; a keyed retry goes to the peer again and changes nothing here.
    let mut lane = admit("Remote three", "k5").unwrap().expect("admitted");
    lane.sending("corr-5").unwrap();
    lane.started("corr-5", Some(&thread("thr_b5")));
    let mut retry = admit("Remote three", "k5")
        .unwrap()
        .expect("passes through");
    retry.sending("corr-6").unwrap();
    retry.failed();
    work_ledger::with(&host, |l| {
        let e = l.entry_for_thread(&thread("thr_b5")).expect("still held");
        assert_eq!(e.remote.as_ref().unwrap().correlations, ["corr-5"]);
    });
    // Progress keeps it, the worker's failure frees it.
    work_ledger::remote_reported(
        &host,
        "corr-5",
        &thread("thr_b5"),
        OriginReportStatus::Progress,
    );
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 1));
    work_ledger::remote_reported(
        &host,
        "corr-5",
        &thread("thr_b5"),
        OriginReportStatus::Failed,
    );
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 0));
    // Its result came here: a keyed retry goes to the peer (which answers from its record)
    // and takes no lane.
    let mut late = admit("Remote three", "k5")
        .unwrap()
        .expect("passes through");
    late.sending("corr-7").unwrap();
    late.started("corr-5", Some(&thread("thr_b5")));
    work_ledger::with(&host, |l| assert!(l.entries.is_empty(), "{:?}", l.entries));
    // Work whose lane the silence bound freed was never seen to end: a keyed retry that the
    // peer answers as a replay of it holds a lane again, until its report.
    let mut quiet = admit("Remote four", "k8").unwrap().expect("admitted");
    quiet.sending("corr-8").unwrap();
    quiet.started("corr-8", Some(&thread("thr_b8")));
    let alerts = watchdog::tick(&host, watchdog::now_ms() + 5 * HOUR);
    assert!(
        alerts
            .iter()
            .any(|a| matches!(a, WatchdogAlert::RemoteSilent { .. })),
        "{alerts:?}"
    );
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 0, "reclaimed"));
    let mut again = admit("Remote four", "k8").unwrap().expect("admitted");
    again.sending("corr-9").unwrap();
    again.started("corr-8", Some(&thread("thr_b8")));
    work_ledger::with(&host, |l| {
        assert_eq!(l.running(&b), 1, "the replayed worker may still run");
        assert!(l.entry_for_thread(&thread("thr_b8")).is_some());
    });
    work_ledger::remote_reported(
        &host,
        "corr-8",
        &thread("thr_b8"),
        OriginReportStatus::Completed,
    );
    work_ledger::with(&host, |l| assert_eq!(l.running(&b), 0));
    // Kept on disk.
    let stored = WorkLedger::load(&work_ledger::path(&host)).unwrap();
    assert!(stored.entries.is_empty(), "{:?}", stored.entries);

    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

/// Review R1 (P1): a remote start whose frame may have left is never taken over by a later call
/// for the same work, however long its answer takes: that call joins it, and the first frame's
/// report still settles it. Nor is one a call here still holds. Only a start with nothing sent
/// and no call under way (it died with a restart) is presumed lost after the stall window.
#[test]
fn a_remote_start_with_a_frame_out_is_not_presumed_lost() {
    let mut l = WorkLedger::default();
    let b = bot("b");
    assert_eq!(
        l.request(remote_req("Remote one", "r1"), T0),
        start_key("Remote one")
    );
    assert!(l.remote_sending(&b, "r1", "corr-1").unwrap());
    assert_eq!(
        l.request(remote_req("Remote one", "r2"), T0 + 20 * MIN),
        Admission::JoinedNote {
            existing_thread_id: None
        }
    );
    let e = l.entries.iter().find(|e| e.remote.is_some()).unwrap();
    assert_eq!(e.request_id.as_deref(), Some("r1"));
    assert_eq!(e.remote.as_ref().unwrap().correlations, ["corr-1"]);
    assert_eq!(
        l.remote_report("corr-1", &thread("thr_b1"), true, T0 + 21 * MIN),
        Some(RemoteSettled::Done(None))
    );

    assert_eq!(
        l.request(remote_req("Remote two", "r3"), T0),
        start_key("Remote two")
    );
    assert_eq!(
        l.request_with(remote_req("Remote two", "r4"), T0 + 20 * MIN, |id| id
            == "r3"),
        Admission::JoinedNote {
            existing_thread_id: None
        },
        "a call here still holds it"
    );
    assert_eq!(
        l.request(remote_req("Remote two", "r5"), T0 + 20 * MIN),
        start_key("Remote two")
    );
    let e = l
        .entries
        .iter()
        .find(|e| e.work_key == "remote two")
        .unwrap();
    assert_eq!(e.request_id.as_deref(), Some("r5"));
    assert_eq!(l.running(&b), 1);
}

/// Review R1/R2 (P2): every frame whose answer was lost may be the one running on the peer,
/// so none is forgotten; past the bound a further frame is refused until a report settles it.
#[test]
fn unanswered_frames_are_bounded_and_never_forgotten() {
    let mut l = WorkLedger::default();
    let b = bot("b");
    assert_eq!(
        l.request(remote_req("Remote one", "r1"), T0),
        start_key("Remote one")
    );
    for i in 1..=work_ledger::REMOTE_CORRELATIONS_MAX {
        assert!(l.remote_sending(&b, "r1", &format!("corr-{i}")).unwrap());
    }
    assert!(l.remote_sending(&b, "r1", "corr-extra").is_err());
    let c = &l.entries[0].remote.as_ref().unwrap().correlations;
    assert_eq!(c.len(), work_ledger::REMOTE_CORRELATIONS_MAX);
    assert!(!c.iter().any(|c| c == "corr-extra"));
    // Any of them settles it, the last as well as the first.
    let last = format!("corr-{}", work_ledger::REMOTE_CORRELATIONS_MAX);
    assert_eq!(
        l.remote_report(&last, &thread("thr_b1"), true, T0 + 1),
        Some(RemoteSettled::Done(None))
    );
}

/// Review R1 (P1, P2) on the host: calls of one remote request under way at once free its lane
/// only with the last one (one that gives up does not drop the lane another is about to use),
/// and a frame whose correlation cannot be written does not leave.
#[tokio::test]
async fn concurrent_calls_of_one_remote_request_free_its_lane_only_with_the_last() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let main = host.bots_snapshot()[0].clone();
    let b = main.bot_id.clone();
    let bot_thread = main.session_thread_id.clone();
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 1));
    let admit = |title: &str, key: &str| {
        work_ledger::admit_remote_start(&host, &bot_thread, title, "do it", Some(key), "peer-b")
    };

    let first = admit("Remote one", "k1").unwrap().expect("admitted");
    let mut second = admit("Remote one", "k1")
        .unwrap()
        .expect("same request, same lane");
    let queued = ok_value(*admit("Remote two", "k2").err().expect("queued"));
    assert_eq!(queued["admission"], "QUEUED", "{queued}");
    drop(first);
    work_ledger::with(&host, |l| {
        assert!(
            l.entries.iter().any(|e| e.work_key == "remote one"),
            "the other call still holds it: {:?}",
            l.entries
        );
        assert_eq!(l.queued(&b).len(), 1, "nothing promoted");
    });
    second.sending("corr-2").unwrap();
    second.started("corr-2", Some(&thread("thr_b2")));
    work_ledger::with(&host, |l| {
        let e = l.entry_for_thread(&thread("thr_b2")).expect("bound");
        assert_eq!(e.remote.as_ref().unwrap().correlations, ["corr-2"]);
        assert_eq!(l.running(&b), 1);
    });

    // Review R2 (P1): a start a call here still holds is never taken over by another request
    // for the same work, however old it is.
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 3));
    let held = admit("Remote old", "k-old").unwrap().expect("admitted");
    work_ledger::with(&host, |l| {
        let e = l
            .entries
            .iter_mut()
            .find(|e| e.work_key == "remote old")
            .unwrap();
        e.started_at_ms = Some(watchdog::now_ms() - 20 * MIN);
    });
    let joined = ok_value(*admit("Remote old", "k-new").err().expect("joined"));
    assert_eq!(joined["admission"], "JOINED_NOTE", "{joined}");
    let old_request = format!("key:{bot_thread}:k-old");
    work_ledger::with(&host, |l| {
        let e = l
            .entries
            .iter()
            .find(|e| e.work_key == "remote old")
            .unwrap();
        assert_eq!(e.request_id.as_deref(), Some(old_request.as_str()));
    });
    drop(held);
    work_ledger::with(&host, |l| {
        assert!(!l.entries.iter().any(|e| e.work_key == "remote old"));
    });

    // The ledger file cannot be written: the frame must not leave, nothing is recorded.
    work_ledger::with(&host, |l| l.set_max_lanes(&b, 4));
    let mut third = admit("Remote three", "k3").unwrap().expect("admitted");
    let file = work_ledger::path(&host);
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    std::fs::write(file.join("block"), b"x").unwrap();
    assert!(third.sending("corr-3").is_err());
    std::fs::remove_dir_all(&file).unwrap();
    work_ledger::with(&host, |l| {
        assert!(
            !l.entries.iter().any(|e| e
                .remote
                .as_ref()
                .is_some_and(|r| r.correlations.iter().any(|c| c == "corr-3"))),
            "{:?}",
            l.entries
        );
    });
    drop(third);
    work_ledger::with(&host, |l| {
        assert!(!l.entries.iter().any(|e| e.work_key == "remote three"));
    });

    // Review R2 (P2): a call of the same request whose admission fails (the file cannot be
    // written) gives its count back; the last call that gives up frees the unsent lane.
    let fourth = admit("Remote five", "k9").unwrap().expect("admitted");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    std::fs::write(file.join("block"), b"x").unwrap();
    let refused = *admit("Remote five", "k9").err().expect("not written");
    assert_eq!(error_reason(refused), "work_ledger_unavailable");
    std::fs::remove_dir_all(&file).unwrap();
    work_ledger::with(&host, |l| {
        assert!(
            l.entries.iter().any(|e| e.work_key == "remote five"),
            "the first call holds it"
        );
    });
    drop(fourth);
    work_ledger::with(&host, |l| {
        assert!(
            !l.entries.iter().any(|e| e.work_key == "remote five"),
            "{:?}",
            l.entries
        );
    });

    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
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

/// GOAT 1 channelWorkerStall.ts:6-43 @ 916b5ccc1b2: a worker run quiet for 20 minutes is told to
/// the person once per quiet stretch (key stall:<work>:<run>:<lastActivityAt>) on the origin
/// surface, the bot's thread, as a notice line (not the inbox, not a wake of the bot). Wait keeps
/// that stretch quiet; progress starts a new stretch that is reported again.
#[tokio::test]
async fn a_stalled_worker_is_told_to_the_person_once_per_quiet_stretch_and_wait_quiets_it() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, bot_thread, card) = worker(&host, "Build Release");
    watchdog::observe(&host, &running(&card), T0);
    let inputs_before = input_ids(&host, &bot_thread).len();
    assert!(watchdog::tick(&host, T0 + 20 * MIN - 1).is_empty());
    let alerts = watchdog::tick(&host, T0 + 20 * MIN);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    let key = alerts[0].id();
    assert_eq!(
        key,
        format!("stall:{}:run-1:2027-01-15T08:00:00.000Z", card.id)
    );
    watchdog::flush(&host, T0 + 20 * MIN).await;
    let sent = stall_notices(&host, &bot_thread);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let n = &sent[0];
    assert_eq!(n.kind, goat2_contracts::NotifyKind::Notice);
    assert_eq!(
        n.source,
        Some(goat2_contracts::NotificationSource::Watchdog)
    );
    assert_eq!(n.run_id, None);
    assert_eq!(
        n.stall,
        Some(goat2_contracts::WorkStall {
            thread_id: card.id.clone(),
            run_id: RunId::new("run-1"),
            last_activity_at: "2027-01-15T08:00:00.000Z".into(),
        })
    );
    assert_eq!(
        n.text,
        "\"Build Release\" has made no progress for 20 minutes. It may be stuck: stop it, or keep waiting."
    );
    assert_eq!(
        input_ids(&host, &bot_thread).len(),
        inputs_before,
        "the person is told; the bot is not woken"
    );
    assert!(
        host.store()
            .fold(&bot_thread)
            .unwrap()
            .open_requests
            .is_empty(),
        "a stall notice is not an inbox item"
    );
    work_ledger::with(&host, |l| {
        assert!(l.entry_for_thread(&card.id).unwrap().stall_alerted);
    });

    // Wait: the row leaves no-progress and that quiet stretch stays quiet.
    assert!(
        !watchdog::stall_wait(
            &host,
            &card.id,
            &RunId::new("run-1"),
            "2027-01-15T07:00:00.000Z"
        ),
        "a Wait from an older stretch does not quiet this one"
    );
    assert!(watchdog::stall_wait(
        &host,
        &card.id,
        &RunId::new("run-1"),
        "2027-01-15T08:00:00.000Z"
    ));
    assert!(!watchdog::stall_wait(
        &host,
        &card.id,
        &RunId::new("run-other"),
        "2027-01-15T08:00:00.000Z"
    ));
    work_ledger::with(&host, |l| {
        assert!(l.entry_for_thread(&card.id).unwrap().stall_waited);
    });
    assert!(watchdog::tick(&host, T0 + 3 * HOUR).is_empty());
    watchdog::flush(&host, T0 + 3 * HOUR).await;
    assert_eq!(
        stall_notices(&host, &bot_thread).len(),
        1,
        "one per quiet stretch"
    );

    // Progress ends the stretch; the next quiet one is reported again, under a new key.
    let mut later = running(&card);
    later.card_seq += 10;
    watchdog::observe(&host, &later, T0 + 3 * HOUR);
    work_ledger::with(&host, |l| {
        let e = l.entry_for_thread(&card.id).unwrap();
        assert!(!e.stall_alerted && !e.stall_waited);
    });
    let again = watchdog::tick(&host, T0 + 3 * HOUR + 20 * MIN);
    assert_eq!(again.len(), 1);
    assert_ne!(again[0].id(), key);
    watchdog::flush(&host, T0 + 3 * HOUR + 20 * MIN).await;
    assert_eq!(stall_notices(&host, &bot_thread).len(), 2);
    host.shutdown().await;
}

/// A notice already written (the host stopped before it recorded the delivery) is not written
/// twice when the outbox retries it.
#[tokio::test]
async fn a_retried_stall_notice_is_written_once() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, bot_thread, card) = worker(&host, "Docs");
    watchdog::observe(&host, &running(&card), T0);
    watchdog::tick(&host, T0 + 20 * MIN);
    let pending = work_ledger::with(&host, |l| l.outbox.clone());
    watchdog::flush(&host, T0 + 20 * MIN).await;
    // The same notice queued again, as after a restart that lost the sent mark.
    work_ledger::with(&host, |l| {
        l.sent.clear();
        l.outbox = pending.clone();
    });
    watchdog::flush(&host, T0 + 21 * MIN).await;
    assert_eq!(stall_notices(&host, &bot_thread).len(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn work_stall_stop_rejects_when_watchdog_is_off() {
    // test_host_with_fake turns the host's watchdog switch off (HostOptions::bot_watchdog).
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = test_host_with_fake(dir.path()).await;
    assert!(!crate::api::WsHost::serves_bot_stall_stop(&host));
    let (_, _, card) = worker(&host, "Index");
    stall_send(&host, &card.id, "off-first").await;
    let active = stall_active(&host, &card.id, None).await;
    let turn = stall_engine_started(&fake, &card.id, None).await;
    let run = active.active_run_id.clone().unwrap();
    watchdog::observe(&host, &active, T0);
    assert_eq!(watchdog::tick(&host, T0 + 20 * MIN).len(), 1);
    let command = goat2_contracts::ClientFrame::WorkStallStop {
        req_id: "r-stop".into(),
        client_request_id: "stop".into(),
        thread_id: card.id.clone(),
        run_id: run,
        last_activity_at: "2027-01-15T08:00:00.000Z".into(),
    };
    let error = crate::api::WsHost::command(&host, command)
        .await
        .unwrap_err();
    assert_eq!(error.reason, "not_available");
    assert_eq!(fake.active_turn(&card.id).as_deref(), Some(turn.as_str()));
    host.shutdown().await;
}

#[tokio::test]
async fn work_stall_stop_does_not_interrupt_a_stopping_run_twice() {
    use crate::engine::fake::FakeCall;
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = test_host_with_fake(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let (_, _, card) = worker(&host, "Index");
    stall_send(&host, &card.id, "start-for-stop").await;
    let active = stall_active(&host, &card.id, None).await;
    let turn = stall_engine_started(&fake, &card.id, None).await;
    let run = active.active_run_id.clone().unwrap();
    watchdog::observe(&host, &active, T0);
    assert_eq!(watchdog::tick(&host, T0 + 20 * MIN).len(), 1);
    fake.hold_interrupts(true);
    for key in ["stop-first", "stop-second"] {
        crate::api::WsHost::command(&host, stall_stop_frame(&card.id, &run, key))
            .await
            .expect("stopping is acknowledged");
    }
    let calls = fake.calls();
    assert_eq!(calls.iter().filter(|call| matches!(call, FakeCall::Interrupt { thread_id, .. } if thread_id == &card.id)).count(), 1);
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, FakeCall::Shutdown { thread_id } if thread_id == &card.id))
    );
    assert_eq!(fake.active_turn(&card.id).as_deref(), Some(turn.as_str()));
    assert_eq!(fake.release_interrupts(&card.id), 1);
    fake.hold_interrupts(false);
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

#[tokio::test]
async fn work_stall_stop_only_accepts_unwaited_current_stretch() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = test_host_with_fake(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let (_, _, card) = worker(&host, "Index");
    stall_send(&host, &card.id, "wait-first").await;
    let active = stall_active(&host, &card.id, None).await;
    let turn = stall_engine_started(&fake, &card.id, None).await;
    watchdog::observe(&host, &active, T0);
    assert_eq!(watchdog::tick(&host, T0 + 20 * MIN).len(), 1);
    let run = active.active_run_id.clone().unwrap();
    let at = "2027-01-15T08:00:00.000Z";
    assert!(watchdog::stall_can_stop(&host, &card.id, &run, at));
    assert!(!watchdog::stall_can_stop(
        &host,
        &card.id,
        &run,
        "old-stretch"
    ));
    assert!(watchdog::stall_wait(&host, &card.id, &run, at));
    assert!(
        crate::api::WsHost::command(&host, stall_stop_frame(&card.id, &run, "waited-stop"))
            .await
            .is_err()
    );
    assert!(!watchdog::stall_can_stop(&host, &card.id, &run, at));
    assert_eq!(fake.active_turn(&card.id).as_deref(), Some(turn.as_str()));
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

#[tokio::test]
async fn work_stall_stop_interrupts_the_current_worker_run() {
    use goat2_contracts::{ClientFrame, InputMode};
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = test_host_with_fake(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let (_, _, card) = worker(&host, "Index");
    crate::api::WsHost::command(
        &host,
        ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r-input".into(),
            client_request_id: "input".into(),
            thread_id: card.id.clone(),
            text: "work".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        },
    )
    .await
    .unwrap();
    let running = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let card = host.store().card(&card.id).unwrap();
            if card.active_run_id.is_some() {
                break card;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("worker starts");
    let run = running.active_run_id.clone().unwrap();
    let turn = stall_engine_started(&fake, &card.id, None).await;
    watchdog::observe(&host, &running, T0);
    assert_eq!(watchdog::tick(&host, T0 + 20 * MIN).len(), 1);
    crate::api::WsHost::command(
        &host,
        ClientFrame::WorkStallStop {
            req_id: "r-stop".into(),
            client_request_id: "stop".into(),
            thread_id: card.id.clone(),
            run_id: run,
            last_activity_at: "2027-01-15T08:00:00.000Z".into(),
        },
    )
    .await
    .expect("stalled run stopped");
    assert_ne!(fake.active_turn(&card.id).as_deref(), Some(turn.as_str()));
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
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
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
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

#[tokio::test]
async fn work_stall_stop_refuses_replacement_run() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = test_host_with_fake(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let (_, _, card) = worker(&host, "Index");
    stall_send(&host, &card.id, "first").await;
    let first = stall_active(&host, &card.id, None).await;
    let first_turn = stall_engine_started(&fake, &card.id, None).await;
    let old = first.active_run_id.clone().unwrap();
    watchdog::observe(&host, &first, T0);
    assert_eq!(watchdog::tick(&host, T0 + 20 * MIN).len(), 1);
    stall_send(&host, &card.id, "second").await;
    assert!(fake.finish_turn(&card.id, "finished"));
    let second = stall_active(&host, &card.id, Some(&old)).await;
    let new_turn = stall_engine_started(&fake, &card.id, Some(&first_turn)).await;
    watchdog::observe(&host, &second, T0 + 21 * MIN);
    assert!(
        crate::api::WsHost::command(&host, stall_stop_frame(&card.id, &old, "old-stop"))
            .await
            .is_err()
    );
    assert_eq!(
        host.store().card(&card.id).unwrap().active_run_id,
        second.active_run_id
    );
    assert_eq!(
        fake.active_turn(&card.id).as_deref(),
        Some(new_turn.as_str())
    );
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

#[tokio::test]
async fn work_stall_stop_race_refuses_replacement_run() {
    let dir = tempfile::tempdir().unwrap();
    let (host, fake) = test_host_with_fake(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let (_, _, card) = worker(&host, "Index");
    stall_send(&host, &card.id, "first").await;
    let first = stall_active(&host, &card.id, None).await;
    let first_turn = stall_engine_started(&fake, &card.id, None).await;
    let old = first.active_run_id.clone().unwrap();
    watchdog::observe(&host, &first, T0);
    assert_eq!(watchdog::tick(&host, T0 + 20 * MIN).len(), 1);
    stall_send(&host, &card.id, "second").await;
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
    *crate::core::commands::STALL_STOP_HOOK.lock().unwrap() =
        Some((card.id.clone(), entered_tx, resume_rx));
    let h = host.clone();
    let frame = stall_stop_frame(&card.id, &old, "race-stop");
    let stop = tokio::spawn(async move { crate::api::WsHost::command(&h, frame).await });
    tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
        .await
        .unwrap()
        .unwrap();
    assert!(fake.finish_turn(&card.id, "finished"));
    let second = stall_active(&host, &card.id, Some(&old)).await;
    let new_turn = stall_engine_started(&fake, &card.id, Some(&first_turn)).await;
    resume_tx.send(()).unwrap();
    assert!(stop.await.unwrap().is_err());
    assert_eq!(
        host.store().card(&card.id).unwrap().active_run_id,
        second.active_run_id
    );
    assert_eq!(
        fake.active_turn(&card.id).as_deref(),
        Some(new_turn.as_str())
    );
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    host.shutdown().await;
}

/// The person's Wait reaches the ledger through the command path (`work_stall_wait`), and the
/// host announces the feature only while the watchdog runs.
#[tokio::test]
async fn work_stall_wait_is_answered_on_the_command_path() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    assert_eq!(
        crate::api::WsHost::serves_bot_stall_alerts(&host),
        host.options().bot_watchdog,
        "host_status.botStallAlerts follows GOAT2_BOT_WATCHDOG"
    );
    assert_eq!(
        crate::api::WsHost::serves_bot_stall_stop(&host),
        host.options().bot_watchdog,
        "host_status.botStallStop follows GOAT2_BOT_WATCHDOG"
    );
    let (_, _, card) = worker(&host, "Index");
    watchdog::observe(&host, &running(&card), T0);
    assert_eq!(watchdog::tick(&host, T0 + 20 * MIN).len(), 1);
    let wait = |run: &str, key: &str| goat2_contracts::ClientFrame::WorkStallWait {
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: card.id.clone(),
        run_id: RunId::new(run),
        last_activity_at: "2027-01-15T08:00:00.000Z".into(),
    };
    crate::api::WsHost::command(&host, wait("run-1", "wait-1"))
        .await
        .expect("waited");
    work_ledger::with(&host, |l| {
        assert!(l.entry_for_thread(&card.id).unwrap().stall_waited);
    });
    let refused = crate::api::WsHost::command(&host, wait("run-gone", "wait-2")).await;
    assert!(refused.is_err(), "{refused:?}");
    host.shutdown().await;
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

/// Lane goat2_p7_host_events S5 (PRD part7/multi-bot "screens"): a bot's work rows follow the
/// ledger and the worker's card: Working, No progress (and back on Wait), Waiting for you,
/// Waiting reset (usage limit), Done; work over the lane limit is Queued.
#[tokio::test]
async fn work_rows_follow_the_ledger_and_the_workers_card() {
    use goat2_contracts::BotWorkState;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (b, _, card) = worker(&host, "Build Release");
    watchdog::observe(&host, &running(&card), T0);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Working);
    let row = watchdog::work_rows(&host, &b).remove(0);
    assert_eq!(row.title, "Build Release");
    assert_eq!(row.since, "2027-01-15T08:00:00.000Z");

    watchdog::tick(&host, T0 + 20 * MIN);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::NoProgress);
    assert!(watchdog::stall_wait(
        &host,
        &card.id,
        &RunId::new("run-1"),
        "2027-01-15T08:00:00.000Z"
    ));
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Working);

    open_request(&host, &card.id, "req-q", RequestKind::Question);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::WaitingForYou);
    close_request(&host, &card.id, "req-q");
    open_usage_limit(
        &host,
        &card.id,
        "req-limit",
        Some("2027-01-15T13:00:00.000Z"),
        None,
    );
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::WaitingReset);
    close_request(&host, &card.id, "req-limit");
    // goat-si/goat#5084: a usage limit whose reset is unknown needs a person, with no resumeAt:
    // GOAT's own next look (marked context) or one an older build wrote without an expiry.
    open_usage_limit(
        &host,
        &card.id,
        "req-limit-guess",
        Some("2027-01-15T08:25:00.000Z"),
        Some(goat2_host_ports::core::usage_limit::USAGE_LIMIT_RESET_UNKNOWN_CONTEXT),
    );
    let row = watchdog::work_rows(&host, &b).remove(0);
    assert_eq!(row.state, BotWorkState::WaitingForYou, "{row:?}");
    assert_eq!(row.resume_at, None);
    close_request(&host, &card.id, "req-limit-guess");
    open_request(&host, &card.id, "req-limit-legacy", RequestKind::UsageLimit);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::WaitingForYou);
    close_request(&host, &card.id, "req-limit-legacy");

    watchdog::observe(&host, &ended(&card, LatestRunOutcome::Completed), T0 + HOUR);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Done);

    // Over the lane limit: the fifth piece waits in the queue.
    work_ledger::with(&host, |l| {
        for i in 0..5 {
            l.request(
                WorkRequest {
                    bot_id: b.clone(),
                    work_key: format!("w{i}"),
                    target_machine: None,
                    task: format!("do w{i}"),
                    origin: WorkOrigin::Bot,
                    resume: false,
                    request_id: None,
                    remote: false,
                },
                T0 + HOUR,
            );
        }
    });
    let rows = watchdog::work_rows(&host, &b);
    assert!(
        rows.iter().any(|r| r.work_key == "w4"
            && r.state == BotWorkState::Queued
            && r.thread_id.is_none()),
        "{rows:?}"
    );
    host.shutdown().await;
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

/// Domain 3 unwired audit: no producer opens a `usage_limit` request, but both engines report a
/// provider usage limit (HTTP 429, `usageLimitExceeded`) as a retry the run waits on
/// (`ThreadCard::provider_wait`). A worker held by that wait is "Waiting reset" on the bot's Work
/// list, from when the wait began, with `resumeAt` when the provider named a reset time; any
/// other retry leaves it Working.
#[tokio::test]
async fn a_worker_waiting_on_a_usage_limit_retry_is_waiting_reset() {
    use goat2_contracts::{BotWorkState, ProviderFailureClass};
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (b, _, card) = worker(&host, "Ship Docs");
    watchdog::observe(&host, &running(&card), T0);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Working);

    host.runtime_update(&card.id, |rt| {
        rt.provider_wait = Some(usage_limit_wait(
            ProviderFailureClass::UsageLimit,
            Some("2027-01-15T09:00:00.000Z"),
        ));
    });
    let row = watchdog::work_rows(&host, &b).remove(0);
    assert_eq!(row.state, BotWorkState::WaitingReset, "{row:?}");
    assert_eq!(row.resume_at.as_deref(), Some("2027-01-15T09:00:00.000Z"));
    assert_eq!(row.since, "2027-01-15T08:30:00.000Z");

    host.runtime_update(&card.id, |rt| {
        rt.provider_wait = Some(usage_limit_wait(ProviderFailureClass::UsageLimit, None));
    });
    let row = watchdog::work_rows(&host, &b).remove(0);
    assert_eq!(row.state, BotWorkState::WaitingReset, "{row:?}");
    assert_eq!(row.resume_at, None);

    host.runtime_update(&card.id, |rt| {
        rt.provider_wait = Some(usage_limit_wait(ProviderFailureClass::TransportError, None));
    });
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Working);

    host.runtime_update(&card.id, |rt| rt.provider_wait = None);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Working);
    host.shutdown().await;
}

/// The actor serves a provider wait by republishing the worker's card as `Refreshed` (same
/// cardSeq): the supervisor sends the bot's changed rows then, not on its next tick.
#[tokio::test]
async fn a_refreshed_worker_card_sends_the_changed_rows() {
    use goat2_contracts::{BotWorkState, ProviderFailureClass};
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let mut rx = host.subscribe_card_updates();
    let (b, _, card) = worker(&host, "Ship Docs");
    // As the supervisor test: the worker's newest stored card passes first (bounded wait).
    let newest = host.store().card(&card.id).unwrap().card_seq;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let update = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .expect("the worker's card is relayed")
            .expect("cards channel open");
        if let crate::api::CardUpdate::Changed(c) = update
            && c.id == card.id
            && c.card_seq >= newest
        {
            break;
        }
    }
    watchdog::start_supervisor(&host);
    let _ = host
        .card_sender()
        .send(crate::api::CardUpdate::Changed(Arc::new(running(&card))));
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while work_ledger::with(&host, |l| l.entry_for_thread(&card.id).map(|e| e.state))
        != Some(WorkState::Running)
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "a running worker is tracked"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core bot/work_ledger_tests.rs
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Working);

    host.runtime_update(&card.id, |rt| {
        rt.provider_wait = Some(usage_limit_wait(ProviderFailureClass::UsageLimit, None));
    });
    let _ = host
        .card_sender()
        .send(crate::api::CardUpdate::Refreshed(Arc::new(running(&card))));
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let update = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .expect("the bot's rows are sent before the next tick")
            .expect("cards channel open");
        if let crate::api::CardUpdate::BotWorkChanged { bot_id, rows } = update
            && bot_id == b
            && rows.iter().any(|r| {
                r.thread_id.as_ref() == Some(&card.id) && r.state == BotWorkState::WaitingReset
            })
        {
            break;
        }
    }
    host.shutdown().await;
}

/// `bot_work_changed` goes out when a bot's rows change, not on every card of its worker.
#[tokio::test]
async fn bot_work_changed_is_sent_only_when_the_rows_change() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let mut rx = host.subscribe_card_updates();
    let (b, _, card) = worker(&host, "Index");
    let changes = |rx: &mut tokio::sync::broadcast::Receiver<crate::api::CardUpdate>| {
        let mut out = Vec::new();
        while let Ok(update) = rx.try_recv() {
            if let crate::api::CardUpdate::BotWorkChanged { bot_id, rows } = update {
                out.push((bot_id, rows));
            }
        }
        out
    };
    changes(&mut rx);
    watchdog::observe(&host, &running(&card), T0);
    let first = changes(&mut rx);
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0].0, b);
    assert_eq!(first[0].1.len(), 1);
    watchdog::observe(&host, &running(&card), T0 + MIN);
    assert!(changes(&mut rx).is_empty(), "same rows, nothing sent");
    watchdog::tick(&host, T0 + 20 * MIN);
    let stalled = changes(&mut rx);
    assert_eq!(stalled.len(), 1);
    assert_eq!(
        stalled[0].1[0].state,
        goat2_contracts::BotWorkState::NoProgress
    );
    host.shutdown().await;
}

/// `list_bot_work` on the command path, and the capability the host announces with it.
#[tokio::test]
async fn list_bot_work_is_answered_on_the_command_path() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    assert!(
        crate::api::WsHost::serves_bot_work_ledger(&host),
        "host_status.botWorkLedger is on while the watchdog runs"
    );
    let (b, _, card) = worker(&host, "Deploy");
    watchdog::observe(&host, &running(&card), T0);
    let value = crate::api::WsHost::command(
        &host,
        goat2_contracts::ClientFrame::ListBotWork {
            req_id: "r".into(),
            client_request_id: "list-work-1".into(),
            bot_id: b.clone(),
        },
    )
    .await
    .expect("rows");
    let rows = value.bot_work.expect("botWork");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].thread_id.as_ref(), Some(&card.id));
    let missing = crate::api::WsHost::command(
        &host,
        goat2_contracts::ClientFrame::ListBotWork {
            req_id: "r".into(),
            client_request_id: "list-work-2".into(),
            bot_id: BotId::new("no-such-bot"),
        },
    )
    .await;
    assert!(missing.is_err());

    // S5 review R2 P1: with the watchdog off, the ledger (saved by an earlier run with the
    // switch on) stays unread: the capability is false and the command answers no rows.
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir.path());
    assert!(
        !host.options().bot_watchdog,
        "test_host keeps the switch off"
    );
    {
        assert!(!crate::api::WsHost::serves_bot_work_ledger(&host));
        assert!(crate::api::WsHost::bot_work_rows(&host, &b).is_empty());
        let off = crate::api::WsHost::command(
            &host,
            goat2_contracts::ClientFrame::ListBotWork {
                req_id: "r".into(),
                client_request_id: "list-work-3".into(),
                bot_id: b.clone(),
            },
        )
        .await
        .expect("answered");
        assert_eq!(off.bot_work, Some(Vec::new()), "no rows while switched off");
    }
    host.shutdown().await;
}

/// A worker whose run fails while `RequestKind::UsageLimit` stays open remains `Running` in the
/// work ledger (`waiting_usage_limit: true`), keeps its lane occupied, renders as
/// `BotWorkState::WaitingReset` with `resume_at`, does not trigger false `Stalled` or
/// `SilentDeath` alerts while waiting for reset, and settles normally once the limit clears.
#[tokio::test]
async fn usage_limited_worker_stays_running_as_waiting_reset_until_resumed_or_cleared() {
    use goat2_contracts::{BotWorkState, RequestOutcome, RequestResolved, RunFinished, RunOutcome};
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (b, _, card) = worker(&host, "Nightly Audit");
    let run_id = RunId::new("run-ul-1");
    let reset_at = "2027-01-15T09:00:00.000Z";
    host.store()
        .append(
            &card.id,
            vec![
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: run_id.clone(),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::RequestOpened(RequestOpened {
                    response_mode: None,
                    restart_questions: None,
                    resumed_after_restart: None,
                    computer_use_app: None,
                    opened_at: Some("2027-01-15T08:30:00.000Z".into()),
                    request_id: RequestId::new("usage_limit:1:run-ul-1"),
                    run_id: None,
                    item_id: None,
                    kind: RequestKind::UsageLimit,
                    summary: "Usage limit reached.".into(),
                    context: None,
                    options: None,
                    recommended: None,
                    item: None,
                    origin: None,
                    expires_at: Some(reset_at.into()),
                    secret: None,
                    handoff: None,
                    code_cell_approval: None,
                }),
            ],
        )
        .unwrap();
    let running_card = host.store().card(&card.id).unwrap();
    watchdog::observe(&host, &running_card, T0);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::WaitingReset);

    // The run fails with the thread-level UsageLimit request still open.
    host.store()
        .append(
            &card.id,
            vec![LogEvent::RunFinished(RunFinished {
                run_id: run_id.clone(),
                outcome: RunOutcome::Failed,
                stopped_by: None,
                reason: Some("Usage limit reached.".into()),
                token_usage: None,
                model_unavailable: None,
            })],
        )
        .unwrap();
    let limited_idle = host.store().card(&card.id).unwrap();
    assert!(limited_idle.active_run_id.is_none());
    watchdog::observe(&host, &limited_idle, T0 + MIN);

    let entry = work_ledger::with(&host, |l| l.entry_for_thread(&card.id).cloned()).unwrap();
    assert_eq!(
        entry.state,
        WorkState::Running,
        "lane stays occupied while waiting for reset"
    );
    assert!(entry.waiting_usage_limit);
    let rows = watchdog::work_rows(&host, &b);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].state, BotWorkState::WaitingReset);
    assert_eq!(rows[0].resume_at.as_deref(), Some(reset_at));

    // Watchdog tick long past stall threshold must NOT fire Stalled while waiting_usage_limit.
    watchdog::tick(&host, T0 + 2 * HOUR);
    let entry_after_tick =
        work_ledger::with(&host, |l| l.entry_for_thread(&card.id).cloned()).unwrap();
    assert_eq!(entry_after_tick.state, WorkState::Running);
    assert!(!entry_after_tick.stall_alerted);

    // Once the UsageLimit request is withdrawn and a resumed run completes, the worker settles.
    let run_id_2 = RunId::new("run-ul-2");
    host.store()
        .append(
            &card.id,
            vec![
                LogEvent::RequestResolved(RequestResolved {
                    request_id: RequestId::new("usage_limit:1:run-ul-1"),
                    outcome: RequestOutcome::Withdrawn,
                    option_id: None,
                    text: Some("usage limit reset; auto-resuming".into()),
                    answers: None,
                }),
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: run_id_2.clone(),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                }),
            ],
        )
        .unwrap();
    let resumed_card = host.store().card(&card.id).unwrap();
    watchdog::observe(&host, &resumed_card, T0 + 2 * HOUR + MIN);
    assert_eq!(row_state(&host, &b, &card.id), BotWorkState::Working);

    host.store()
        .append(
            &card.id,
            vec![LogEvent::RunFinished(RunFinished {
                run_id: run_id_2,
                outcome: RunOutcome::Completed,
                stopped_by: None,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            })],
        )
        .unwrap();
    let finished_card = host.store().card(&card.id).unwrap();
    watchdog::observe(&host, &finished_card, T0 + 2 * HOUR + 2 * MIN);
    let ended = work_ledger::with(&host, |l| l.entry_for_thread(&card.id).cloned()).unwrap();
    assert_eq!(ended.state, WorkState::Ended);
    assert!(!ended.waiting_usage_limit);
    host.shutdown().await;
}
