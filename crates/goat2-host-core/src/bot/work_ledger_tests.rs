//! Fake-clock tests of the bot work ledger and its watchdog (Wave 3 S3b).

use std::sync::Arc;

use goat2_contracts::{
    BotId, ChildStarted, EngineConfig, ItemId, LatestRunOutcome, LogEvent, ModelSelection,
    ParentRef, ProviderInstanceId, RequestId, RequestKind, RequestOpened, RequestOrigin, RunId,
    RuntimeMode, ThreadCard, ThreadId, ThreadKind,
};

use super::watchdog::{self, Notice, WatchdogAlert, scan};
use super::work_ledger::{
    self, Admission, Promotion, WorkConfig, WorkLedger, WorkOrigin, WorkRequest, WorkState,
};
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
    assert_eq!(l.stop_by_person(&bot("b"), "nightly deploy", T0), None);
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
    l.stop_by_person(&bot("b"), "deploy", T0);
    let mut resume = req("b", "deploy", WorkOrigin::Person);
    resume.resume = true;
    assert!(matches!(
        l.request(resume, T0 + HOUR),
        Admission::Start { .. }
    ));
    assert_eq!(l.stopped_until(&bot("b"), "deploy", T0 + HOUR), None);

    l.stop_by_person(&bot("b"), "deploy", T0 + 2 * HOUR);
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
    assert_eq!(l.stop_by_person(&bot("b"), "c", T0 + 1), None, "queued");
    let p = l
        .stop_by_person(&bot("b"), "a", T0 + 2)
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
fn a_stalled_worker_is_reported_once_and_progress_rearms_it() {
    let mut l = WorkLedger::default();
    started(&mut l, "b", "w", "t1", T0);
    assert!(scan(&mut l, T0 + 15 * MIN - 1).is_empty());
    let alerts = scan(&mut l, T0 + 15 * MIN);
    assert!(
        matches!(&alerts[..], [WatchdogAlert::Stalled { thread_id: Some(t), last_progress_at_ms, .. }]
            if t == &thread("t1") && *last_progress_at_ms == T0),
        "{alerts:?}"
    );
    assert!(scan(&mut l, T0 + HOUR).is_empty(), "reported once");
    assert!(l.progress(&thread("t1"), T0 + HOUR));
    assert!(scan(&mut l, T0 + HOUR + 15 * MIN - 1).is_empty());
    assert_eq!(scan(&mut l, T0 + HOUR + 15 * MIN).len(), 1, "stalled again");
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
    assert!(l.reported(&thread("t2")));
    assert!(scan(&mut l, T0 + HOUR).is_empty());
    // A worker that runs again is alive.
    started(&mut l, "b", "w3", "t3", T0);
    l.ended(&thread("t3"), false, T0 + MIN);
    l.observe_worker(&bot("b"), "w3", &thread("t3"), None, T0 + 2 * MIN);
    assert_eq!(l.entries[0].state, WorkState::Running);
    assert!(scan(&mut l, T0 + 5 * MIN).is_empty());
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
    l.stop_by_person(&bot("b"), "deploy", T0 + 6);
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
    l.stop_by_person(&bot("c"), "halted", T0);
    assert_eq!(
        scan(&mut l, T0 + 15 * MIN).len(),
        2,
        "stalled + silent death"
    );
    l.save(&file).unwrap();

    let mut back = WorkLedger::load(&file).unwrap();
    assert_eq!(back, l);
    assert!(
        scan(&mut back, T0 + 16 * MIN).is_empty(),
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
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let fake = crate::engine::fake::FakeEngine::new(crate::engine::fake::FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    let host = Host::open(
        HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(fake),
        crate::stall::StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host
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
            }),
            launched_by: None,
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
    watchdog::flush(&host).await;
    let id = format!("bot-watchdog:silent:{}", card.id);
    assert_eq!(
        input_ids(&host, &bot_thread)
            .iter()
            .filter(|i| **i == id)
            .count(),
        1
    );
    assert!(watchdog::tick(&host, T0 + HOUR).is_empty());
    watchdog::flush(&host).await;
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
    let main = host.bots_snapshot()[0].clone();
    // Launched (no child registration): a completed run is its report.
    let card = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            title: "Docs".into(),
            bot_id: None,
            parent: Some(ParentRef {
                thread_id: main.session_thread_id.clone(),
                by_item_id: ItemId::new("item-docs"),
            }),
            launched_by: None,
            side_chat_of: None,
            engine: engine(),
        },
    )
    .unwrap();
    watchdog::observe(&host, &running(&card), T0);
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
    watchdog::flush(&host).await;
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
    watchdog::flush(&host).await;
    let escalation = super::routing::route(&host, &item).and_then(|r| r.escalation);
    assert_eq!(escalation.map(|e| e.by), Some("GOAT watchdog".to_owned()));
    host.shutdown().await;
}

#[tokio::test]
async fn the_supervisor_follows_the_cards_stream() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (_, _, card) = worker(&host, "Watch me");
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
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        }
    };
    let send = |c: ThreadCard| {
        let _ = host
            .inner
            .cards_tx
            .send(crate::api::CardUpdate::Changed(Arc::new(c)));
    };
    send(running(&card));
    assert!(
        tracked(Some(WorkState::Running)).await,
        "a running worker is tracked"
    );
    send(ended(&card, LatestRunOutcome::Failed));
    assert!(tracked(Some(WorkState::Ended)).await, "its end is seen");
    let _ = host.inner.cards_tx.send(crate::api::CardUpdate::Removed {
        thread_id: card.id.clone(),
        card_seq: u64::MAX,
    });
    host.shutdown().await;
}
