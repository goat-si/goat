use std::sync::Arc;

use goat2_contracts::{
    ItemId, LatestRunOutcome, LogEvent, ParentRef, RunFinished, RunOutcome, RunStarted, StoppedBy,
    ThreadId, ThreadKind,
};

use super::super::{WorkLedger, admit_child_start, with};
use crate::core::Host;

async fn host_with(dir: &std::path::Path, watchdog: bool) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let mut opts = crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    opts.bot_watchdog = watchdog;
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host
}

fn bot_thread(host: &Host) -> ThreadId {
    host.bots_snapshot()[0].session_thread_id.clone()
}

fn worker(host: &Host, parent: &ThreadId, title: &str) -> ThreadId {
    let engine = host.store().card(parent).unwrap().engine;
    crate::core::commands::create_thread(
        host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            title: title.into(),
            bot_id: None,
            parent: Some(ParentRef {
                thread_id: parent.clone(),
                by_item_id: ItemId::new(format!("item-{title}")),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine,
        },
    )
    .unwrap()
    .id
}

fn run_started(host: &Host, thread: &ThreadId, run: &str) {
    host.store()
        .append(
            thread,
            vec![LogEvent::RunStarted(RunStarted {
                run_id: run.into(),
                input_ids: vec![],
                generation: 1,
                engine_ref: None,
            })],
        )
        .unwrap();
}

/// 32 calls for one piece of work at once, each with its own request key: how many got a hold
/// (would start a worker) and how many were joined to it.
fn race(host: &Host, parent: &ThreadId, title: &str) -> (Vec<super::super::LaneHold>, usize) {
    let barrier = Arc::new(std::sync::Barrier::new(32));
    let calls: Vec<_> = (0..32)
        .map(|i| {
            let (host, parent, barrier) = (host.clone(), parent.clone(), barrier.clone());
            let title = title.to_owned();
            std::thread::spawn(move || {
                barrier.wait();
                admit_child_start(&host, &parent, &title, "do it", Some(&format!("dup-{i}")))
            })
        })
        .collect();
    let mut holds = Vec::new();
    let mut joined = 0;
    for call in calls {
        match call.join().unwrap() {
            Ok(Some(hold)) => holds.push(hold),
            Ok(None) => panic!("a bot's delegation always goes through the gate"),
            Err(answer) => {
                let value = answer_value(&answer);
                assert_eq!(value["admission"], "JOINED_NOTE", "{value}");
                joined += 1;
            }
        }
    }
    (holds, joined)
}

fn joined_to(host: &Host, parent: &ThreadId, title: &str, key: &str) -> serde_json::Value {
    let answer = admit_child_start(host, parent, title, "again", Some(key))
        .err()
        .expect("joined, nothing started");
    let value = answer_value(&answer);
    assert_eq!(value["admission"], "JOINED_NOTE", "{value}");
    value
}

/// F04 with the watchdog switch off: 32 concurrent duplicates start one worker; the rest share
/// it, while it starts and once it runs. Nothing is written to the ledger's entries.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn switch_off_thirty_two_duplicates_start_once() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_with(dir.path(), false).await;
    let parent = bot_thread(&host);
    let (mut holds, joined) = race(&host, &parent, "Deploy  Docs");
    assert_eq!((holds.len(), joined), (1, 31));
    let mut hold = holds.pop().unwrap();
    // The worker exists: a duplicate names it.
    let child = worker(&host, &parent, "deploy docs");
    hold.bind(&child);
    assert_eq!(
        joined_to(&host, &parent, "Deploy docs", "late-1")["existingThreadId"],
        child.as_str()
    );
    // It runs and its start settles: the store's live worker answers from here.
    run_started(&host, &child, "run-1");
    hold.started();
    assert!(crate::bot::work_ledger::book_quiet(&host).safety.is_empty());
    assert_eq!(
        joined_to(&host, &parent, "DEPLOY DOCS", "late-2")["existingThreadId"],
        child.as_str()
    );
    with(&host, |l: &mut WorkLedger| {
        assert!(
            l.entries.is_empty(),
            "no ledger entries with the switch off"
        )
    });
    // Other work is not held back.
    assert!(matches!(
        admit_child_start(&host, &parent, "Other work", "x", Some("o-1")),
        Ok(Some(_))
    ));
    host.shutdown().await;
}

/// A start that never made its worker gives its claim back.
#[tokio::test]
async fn switch_off_a_dropped_start_frees_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_with(dir.path(), false).await;
    let parent = bot_thread(&host);
    let hold = admit_child_start(&host, &parent, "Index", "x", Some("a"))
        .unwrap()
        .unwrap();
    joined_to(&host, &parent, "index", "b");
    drop(hold);
    assert!(matches!(
        admit_child_start(&host, &parent, "Index", "x", Some("c")),
        Ok(Some(_))
    ));
    host.shutdown().await;
}

/// F04 with the switch on (the work ledger decides): the same race starts one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn switch_on_thirty_two_duplicates_start_once() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_with(dir.path(), true).await;
    let parent = bot_thread(&host);
    let (holds, joined) = race(&host, &parent, "Deploy docs");
    assert_eq!((holds.len(), joined), (1, 31));
    with(&host, |l: &mut WorkLedger| assert_eq!(l.entries.len(), 1));
    drop(holds);
    host.shutdown().await;
}

/// F05 with the switch off: a worker the person stopped blocks its key for a day; the person's
/// resume lifts it.
#[tokio::test]
async fn switch_off_a_person_stop_blocks_the_key_until_the_person_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_with(dir.path(), false).await;
    let parent = bot_thread(&host);
    let bot = host.bots_snapshot()[0].bot_id.clone();
    let child = worker(&host, &parent, "Fix CI");
    run_started(&host, &child, "run-1");
    host.store()
        .append(
            &child,
            vec![LogEvent::RunFinished(RunFinished {
                run_id: "run-1".into(),
                outcome: RunOutcome::Interrupted,
                reason: None,
                stopped_by: Some(StoppedBy::Person),
                token_usage: None,
                model_unavailable: None,
            })],
        )
        .unwrap();
    assert_eq!(
        host.store().card(&child).unwrap().latest_run_outcome,
        Some(LatestRunOutcome::StoppedByPerson)
    );
    for key in ["retry-1", "retry-2"] {
        let answer = admit_child_start(&host, &parent, "fix ci", "again", Some(key))
            .err()
            .expect("stopped");
        let value = answer_value(&answer);
        assert_eq!(value["reason"], "stopped_again", "{value}");
    }
    crate::bot::work_ledger::resume(&host, &bot, "Fix CI").unwrap();
    assert!(matches!(
        admit_child_start(&host, &parent, "Fix CI", "go", Some("after")),
        Ok(Some(_))
    ));
    host.shutdown().await;
}

/// An answer as JSON: the value of an Ok, or `{"reason": ...}` of an error.
fn answer_value(answer: &crate::api::SurfaceResult) -> serde_json::Value {
    match answer {
        crate::api::SurfaceResult::Ok { value, .. } => value.clone(),
        crate::api::SurfaceResult::Error { error } => serde_json::json!({ "reason": error.reason }),
        other => panic!("unexpected answer {other:?}"),
    }
}
/// Another worker of the key finishing after the person's stop does not lift it; the person's
/// own message to the stopped worker does (their resume).
#[tokio::test]
async fn switch_off_only_the_persons_message_to_the_stopped_worker_resumes_it() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_with(dir.path(), false).await;
    let parent = bot_thread(&host);
    let finish = |thread: &ThreadId, run: &str, stopped: bool| {
        run_started(&host, thread, run);
        host.store()
            .append(
                thread,
                vec![LogEvent::RunFinished(RunFinished {
                    run_id: run.into(),
                    outcome: if stopped {
                        RunOutcome::Interrupted
                    } else {
                        RunOutcome::Completed
                    },
                    reason: None,
                    stopped_by: stopped.then_some(StoppedBy::Person),
                    token_usage: None,
                    model_unavailable: None,
                })],
            )
            .unwrap();
    };
    let stopped = worker(&host, &parent, "Fix CI");
    let other = worker(&host, &parent, "fix ci");
    finish(&stopped, "run-a", true);
    finish(&other, "run-b", false);
    assert!(
        admit_child_start(&host, &parent, "fix ci", "x", Some("still-blocked")).is_err(),
        "a later finish of another worker lifts nothing"
    );
    // The person writes to the worker they stopped.
    let accepted: LogEvent = serde_json::from_value(serde_json::json!({
        "type": "input.accepted",
        "inputId": "in-person",
        "from": { "kind": "user" },
        "mode": serde_json::to_value(goat2_contracts::InputMode::Followup).unwrap(),
        "text": "go on",
        "clientRequestId": "in-person",
    }))
    .unwrap();
    crate::bot::guards::observed(
        &host,
        &stopped,
        &[goat2_contracts::LogLine::new(
            1,
            "2026-12-15T00:00:00Z",
            accepted,
        )],
    );
    assert!(matches!(
        admit_child_start(&host, &parent, "Fix CI", "x", Some("free")),
        Ok(Some(_))
    ));
    host.shutdown().await;
}
