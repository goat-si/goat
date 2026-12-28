//! Work that never got a worker leaves the ledger after the stall window (#7631), and only then.

use std::sync::Arc;

use goat2_contracts::{BotId, LogEvent, RunFinished, RunId, RunOutcome, RunStarted, ThreadId};

use crate::bot::HostBots as _;
use crate::bot::watchdog;
use crate::bot::work_ledger::{self, Admission, WorkOrigin, WorkRequest, WorkState};
use crate::core::{Host, HostOptions};
use crate::stall::StallRecorder;

const MIN: i64 = 60_000;

/// A host whose watchdog the test drives by hand, with the ledger's admission on.
async fn open_host(dir: &std::path::Path) -> (Host, BotId, ThreadId) {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let mut opts = HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    opts.bot_watchdog = false;
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.to_path_buf());
    let main = host.bots_snapshot()[0].clone();
    (host, main.bot_id, main.session_thread_id)
}

async fn close(host: Host, dir: &std::path::Path) {
    work_ledger::ADMISSION_ON.lock().unwrap().remove(dir);
    host.shutdown().await;
}

fn ask(bot: &BotId, key: &str) -> WorkRequest {
    WorkRequest {
        bot_id: bot.clone(),
        work_key: key.into(),
        target_machine: None,
        task: format!("do {key}"),
        origin: WorkOrigin::Bot,
        resume: false,
        request_id: Some(format!("r-{key}")),
        remote: false,
    }
}

fn tracked(host: &Host, key: &str) -> bool {
    work_ledger::with(host, |l| l.entries.iter().any(|e| e.work_key == key))
}

/// What the bot is told, newest last.
fn told(host: &Host) -> Vec<String> {
    work_ledger::with(host, |l| {
        l.outbox
            .iter()
            .filter_map(|o| watchdog::bot_text(&o.notice))
            .collect()
    })
}

/// Work an earlier version left queued, released to the bot at the first round.
fn release(host: &Host, bot: &BotId, key: &str, now: i64) {
    work_ledger::with(host, |l| {
        l.request(ask(bot, key), now);
        let e = l.entries.last_mut().unwrap();
        e.state = WorkState::Queued;
        e.started_at_ms = None;
        e.notes.push("mind the tests".into());
    });
    watchdog::tick(host, now);
}

fn deliver_all(host: &Host) {
    work_ledger::with(host, |l| {
        for id in l.outbox.iter().map(|o| o.id.clone()).collect::<Vec<_>>() {
            watchdog::mark_sent(l, id);
        }
    });
}

#[tokio::test]
async fn released_work_the_bot_never_starts_leaves_the_ledger() {
    let dir = tempfile::tempdir().unwrap();
    let (host, bot, _) = open_host(dir.path()).await;
    let now = watchdog::now_ms();
    release(&host, &bot, "docs", now);
    deliver_all(&host);
    watchdog::tick(&host, now + 20 * MIN - 1);
    assert!(tracked(&host, "docs"), "still inside its time to start");
    watchdog::tick(&host, now + 20 * MIN);
    assert!(!tracked(&host, "docs"));
    assert!(watchdog::work_rows(&host, &bot).is_empty());
    let told = told(&host);
    assert!(
        matches!(&told[..], [t] if t.starts_with("[GOAT watchdog: NEVER_STARTED]")
            && t.ends_with("Task: do docs\nJoined note: mind the tests")),
        "the bot is told once, with the task: {told:?}"
    );
    // The bot still wants it: an ordinary new start.
    let again = work_ledger::with(&host, |l| l.request(ask(&bot, "docs"), now + 21 * MIN));
    assert!(matches!(again, Admission::Start { .. }), "{again:?}");
    close(host, dir.path()).await;
}

/// The bot cannot start released work before it was told, however long that takes (the host was off).
#[tokio::test]
async fn released_work_waits_for_its_undelivered_notice() {
    let dir = tempfile::tempdir().unwrap();
    let (host, bot, _) = open_host(dir.path()).await;
    let now = watchdog::now_ms();
    release(&host, &bot, "docs", now);
    let back = now + 5 * 60 * MIN;
    watchdog::tick(&host, back);
    assert!(tracked(&host, "docs"));
    deliver_all(&host);
    watchdog::tick(&host, back + 20 * MIN - 1);
    assert!(tracked(&host, "docs"), "its time starts with the delivery");
    watchdog::tick(&host, back + 20 * MIN);
    assert!(!tracked(&host, "docs"));
    close(host, dir.path()).await;
}

/// The bot is in a long turn when the notice reaches it. Its work is not given up before the bot
/// read the notice and ended the run that read it.
#[tokio::test]
async fn released_work_waits_for_a_bot_that_has_not_read_its_notice() {
    let dir = tempfile::tempdir().unwrap();
    let (host, bot, thread) = open_host(dir.path()).await;
    let now = watchdog::now_ms();
    let log = |event| host.append(&thread, vec![event]).unwrap();
    let run = |id: &str, inputs: &[&str]| {
        LogEvent::RunStarted(RunStarted {
            run_id: RunId::new(id),
            input_ids: inputs
                .iter()
                .map(|i| goat2_contracts::InputId::new(*i))
                .collect(),
            generation: 1,
            engine_ref: None,
        })
    };
    let end = |id: &str| {
        LogEvent::RunFinished(RunFinished {
            run_id: RunId::new(id),
            outcome: RunOutcome::Completed,
            stopped_by: None,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        })
    };
    release(&host, &bot, "docs", now);
    log(run("long", &[]));
    let notice = serde_json::from_value(serde_json::json!({
        "inputId": "notice", "from": { "kind": "system" }, "mode": "followup",
        "text": told(&host)[0], "clientRequestId": "notice",
    }))
    .unwrap();
    log(LogEvent::InputAccepted(notice));
    deliver_all(&host);
    watchdog::tick(&host, now + 25 * MIN);
    assert!(tracked(&host, "docs"), "the bot's run goes on");
    log(end("long"));
    watchdog::tick(&host, now + 26 * MIN);
    assert!(tracked(&host, "docs"), "the notice waits in its queue");
    log(run("reads", &["notice"]));
    // The engine took the run: its messages count as read.
    log(LogEvent::RunAccepted(goat2_contracts::RunAccepted {
        run_id: RunId::new("reads"),
        engine_turn_ref: None,
        actual_execution: None,
    }));
    watchdog::tick(&host, now + 27 * MIN);
    assert!(tracked(&host, "docs"), "the bot may start it in this run");
    log(end("reads"));
    watchdog::tick(&host, now + 28 * MIN);
    assert!(!tracked(&host, "docs"), "it read the notice and went on");
    close(host, dir.path()).await;
}

/// The bot started the work again before the notice about it went out: the notice is dropped.
#[tokio::test]
async fn a_late_notice_about_work_started_again_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let (host, bot, thread) = open_host(dir.path()).await;
    let now = watchdog::now_ms();
    work_ledger::admit(&host, ask(&bot, "build"), now).unwrap();
    watchdog::tick(&host, now + 20 * MIN);
    assert_eq!(told(&host).len(), 1);
    work_ledger::admit(&host, ask(&bot, "build"), now + 21 * MIN).unwrap();
    watchdog::flush(&host, now + 21 * MIN).await;
    assert!(told(&host).is_empty(), "handled");
    let inputs = host.store().fold(&thread).map_or(0, |f| f.counters.inputs);
    assert_eq!(inputs, 0, "the bot is not asked to start it twice");
    close(host, dir.path()).await;
}

/// A start whose process died before it made a worker, read back from disk. The bot heard "no
/// progress" about it from an earlier version already: it still gets the task back.
#[tokio::test]
async fn a_start_that_died_with_its_process_leaves_the_ledger() {
    let dir = tempfile::tempdir().unwrap();
    let (host, bot, _) = open_host(dir.path()).await;
    let now = watchdog::now_ms();
    work_ledger::admit(&host, ask(&bot, "build"), now).unwrap();
    close(host, dir.path()).await;
    let (host, _, _) = open_host(dir.path()).await;
    work_ledger::with(&host, |l| {
        l.entries[0].stall_alerted = true;
        let seq = l.entries[0].seq;
        l.sent.push(format!("bot-watchdog:stalled:{seq}:{now}"));
    });
    watchdog::tick(&host, now + 20 * MIN - 1);
    assert!(tracked(&host, "build"));
    watchdog::tick(&host, now + 20 * MIN);
    assert!(!tracked(&host, "build"));
    let told = told(&host);
    assert!(
        matches!(&told[..], [t] if t.contains("NEVER_STARTED") && t.ends_with("Task: do build")),
        "{told:?}"
    );
    // Stored as an alert kind every earlier version reads: one it does not know would make it
    // put the whole ledger aside.
    work_ledger::with(&host, |l| {
        let stored = serde_json::to_value(&l.outbox[0].notice).unwrap();
        assert_eq!(stored["alert"]["kind"], "stalled");
    });
    close(host, dir.path()).await;
}

/// A call still making its worker past the stall window (the machine slept meanwhile) keeps its
/// entry, so the worker is tracked once it exists. Its failure frees the entry at once, and no
/// ended call is counted as running.
#[tokio::test]
async fn a_slow_start_is_kept_while_its_call_runs() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _, thread) = open_host(dir.path()).await;
    let start = |key: &str| {
        work_ledger::admit_child_start(&host, &thread, key, "task", Some(key))
            .unwrap()
            .unwrap()
    };
    let (mut slow, lost) = (start("slow"), start("lost"));
    let late = watchdog::now_ms() + 60 * MIN;
    watchdog::tick(&host, late);
    let worker = ThreadId::new("thr_slow");
    slow.bind(&worker);
    work_ledger::with(&host, |l| {
        assert_eq!(l.entry_for_thread(&worker).unwrap().work_key, "slow");
    });
    assert!(tracked(&host, "lost"));
    lost.failed();
    assert!(!tracked(&host, "lost"));
    drop(start("dropped"));
    slow.started();
    let counted = host
        .bot_services()
        .work
        .lock()
        .unwrap()
        .local_starting
        .len();
    assert_eq!(counted, 0);
    close(host, dir.path()).await;
}
