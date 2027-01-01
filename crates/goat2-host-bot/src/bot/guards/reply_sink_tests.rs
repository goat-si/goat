use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{InputId, LogEvent, NotifyKind, RunId, RunOutcome, ThreadId};

use super::super::{ReceiptLang, bind, may_send, run_finished, watch};
use super::*;
use crate::core::Host;

async fn host_at(dir: &std::path::Path) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let mut opts = crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.bot_runtime = Some(crate::BotService::FACTORY);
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

/// The `user.notified` lines of `thread`: (kind, text).
fn notified(host: &Host, thread: &ThreadId) -> Vec<(NotifyKind, String)> {
    host.store()
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::UserNotified(n) => Some((n.kind, n.text)),
            _ => None,
        })
        .collect()
}

async fn eventually(what: &str, mut ok: impl FnMut() -> bool) {
    for _ in 0..200 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
    }
    panic!("timed out waiting for {what}");
}

/// P0-05: a run marked internal sends nothing to the person (no ack, no result, no final answer
/// in the chat a channel mirrors) and cannot write the person's memory, whatever it writes;
/// the person's message it carried stays owed, durably, and is answered exactly once.
#[tokio::test]
async fn an_internal_run_reaches_no_person_and_the_owed_reply_is_delivered_once() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_at(dir.path()).await;
    let thread = bot_thread(&host);
    let (board, person, run) = (
        InputId::new("in-board"),
        InputId::new("in-person"),
        RunId::new("run-internal"),
    );
    mark_input(&host, &board, ExecutionOrigin::InternalBoard).unwrap();
    watch(&host, &thread, &person, 1, ReceiptLang::Ko);
    // The person's message was steered into the internal run.
    bind(&host, &run, &[board.clone(), person.clone()]);
    assert_eq!(run_sink(&host, &run), ReplySink::InternalBoard);
    for kind in [NotifyKind::Ack, NotifyKind::Result] {
        assert!(!may_send(&host, &run, kind.clone()), "{kind:?}");
    }
    for target in [
        DeliveryTarget::UserChat,
        DeliveryTarget::ExternalChannel,
        DeliveryTarget::PersonalMemory,
    ] {
        assert!(!may_deliver(&host, &run, target), "{target:?}");
    }
    // Even a reply that does not say NO_REPLY is withheld.
    let before = notified(&host, &thread).len();
    run_finished(
        &host,
        &thread,
        &run,
        &RunOutcome::Completed,
        "internal board summary: card 7 moved",
    );
    assert!(
        notified(&host, &thread)
            .iter()
            .all(|(_, text)| !text.contains("internal board summary")),
        "nothing of the internal run reached the chat"
    );
    // The owed reply is on disk, and the bot was woken to answer it.
    let on_disk = ReplyObligations::load(&dir.path().join(OBLIGATIONS_FILE)).unwrap();
    assert!(on_disk.settled.contains(&person) || on_disk.open.iter().any(|o| o.input_id == person));
    eventually("the owed reply delivered", || owed(&host, &thread) == 0).await;
    let results: Vec<_> = notified(&host, &thread)
        .into_iter()
        .skip(before)
        .filter(|(kind, _)| *kind == NotifyKind::Result)
        .collect();
    assert_eq!(results.len(), 1, "answered exactly once: {results:?}");
    let settled = ReplyObligations::load(&dir.path().join(OBLIGATIONS_FILE)).unwrap();
    assert!(settled.open.is_empty() && settled.settled.contains(&person));
    host.shutdown().await;
}

/// A run with no internal input keeps the person's chat; marks are per run.
#[tokio::test]
async fn unmarked_runs_keep_their_sink() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_at(dir.path()).await;
    let run = RunId::new("run-plain");
    bind(&host, &run, &[InputId::new("plain")]);
    assert_eq!(run_sink(&host, &run), ReplySink::UserChat);
    assert!(may_deliver(&host, &run, DeliveryTarget::PersonalMemory));
    let routine = RunId::new("run-routine");
    mark_run(&host, &routine, ExecutionOrigin::Routine);
    assert_eq!(run_sink(&host, &routine), ReplySink::UserChat);
    mark_run(&host, &routine, ExecutionOrigin::InternalBoard);
    mark_run(&host, &routine, ExecutionOrigin::Person);
    assert_eq!(
        run_sink(&host, &routine),
        ReplySink::InternalBoard,
        "internal stays internal"
    );
    host.shutdown().await;
}

/// An owed reply waiting for a worker survives a restart and is answered once its worker counts as
/// reported.
#[tokio::test]
async fn an_owed_reply_survives_a_restart_and_only_its_wake_settles_it() {
    let dir = tempfile::tempdir().unwrap();
    let thread = {
        let host = host_at(dir.path()).await;
        let thread = bot_thread(&host);
        host.shutdown().await;
        thread
    };
    let worker = ThreadId::new("thr_worker_waiting");
    let mut book = ReplyObligations::default();
    book.open(
        &thread,
        &InputId::new("in-1"),
        "en",
        [worker.clone()].into(),
        1,
    );
    book.save(&dir.path().join(OBLIGATIONS_FILE)).unwrap();
    let host = host_at(dir.path()).await;
    // Its worker has no card here: at start it counts as reported, so the reply is due and the
    // bot is woken to answer it.
    eventually("answered once its worker counted as reported", || {
        owed(&host, &thread) == 0
    })
    .await;
    let settled = ReplyObligations::load(&dir.path().join(OBLIGATIONS_FILE)).unwrap();
    assert!(settled.open.is_empty());
    assert!(settled.settled.contains(&InputId::new("in-1")));
    host.shutdown().await;
}

/// A reply on the same thread by a run that does not carry the owed reply's wake settles
/// nothing; the obligation waits for its worker.
#[tokio::test]
async fn an_unrelated_reply_does_not_settle_an_owed_one() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_at(dir.path()).await;
    let thread = bot_thread(&host);
    let worker = ThreadId::new("thr_worker_busy");
    super::with_obligations(&host, |b| {
        b.open(
            &thread,
            &InputId::new("in-owed"),
            "en",
            [worker.clone()].into(),
            1,
        );
        b.work_finished(&worker);
        assert!(b.has_due(&thread));
        (true, ())
    });
    // A person's new message is answered by its own run.
    let (person, run) = (InputId::new("in-new"), RunId::new("run-new"));
    watch(&host, &thread, &person, 1, ReceiptLang::En);
    bind(&host, &run, &[person]);
    run_finished(
        &host,
        &thread,
        &run,
        &RunOutcome::Completed,
        "Here is the new answer.",
    );
    assert_eq!(
        owed(&host, &thread),
        1,
        "an unrelated reply settles nothing"
    );
    host.shutdown().await;
}

/// A wake whose reply was written just before a restart is settled from the log at start: no
/// second wake, no second answer.
#[tokio::test]
async fn a_reply_already_in_the_log_settles_at_start() {
    use goat2_contracts::{RunStarted, UserNotified};
    let dir = tempfile::tempdir().unwrap();
    let (thread, before) = {
        let host = host_at(dir.path()).await;
        let thread = bot_thread(&host);
        host.store()
            .append(
                &thread,
                vec![
                    LogEvent::RunStarted(RunStarted {
                        run_id: "run-wake".into(),
                        input_ids: vec![InputId::new("in-wake")],
                        generation: 1,
                        engine_ref: None,
                    }),
                    LogEvent::UserNotified(UserNotified {
                        work: None,
                        stall: None,
                        webhook: None,
                        run_id: Some("run-wake".into()),
                        kind: NotifyKind::Result,
                        text: "Here is your answer.".into(),
                        source: Some(goat2_contracts::NotificationSource::Session),
                    }),
                ],
            )
            .unwrap();
        let before = notified(&host, &thread).len();
        host.shutdown().await;
        (thread, before)
    };
    let mut book = ReplyObligations::default();
    book.open(&thread, &InputId::new("in-1"), "en", Default::default(), 1);
    book.next_wake(&thread);
    book.woken(&thread, &InputId::new("in-wake"));
    book.bound_run(&InputId::new("in-wake"), &RunId::new("run-wake"), 0);
    book.save(&dir.path().join(OBLIGATIONS_FILE)).unwrap();
    let host = host_at(dir.path()).await;
    assert_eq!(owed(&host, &thread), 0, "settled from the log");
    tokio::time::sleep(Duration::from_millis(300)).await; // discipline-allow: test-fixed-sleep proves no wake run follows; nothing is awaited from a child
    assert_eq!(notified(&host, &thread).len(), before, "no second answer");
    host.shutdown().await;
}
/// An internal mark stored before the input is sent survives a restart: the run that takes the
/// queued input after it is still internal.
#[tokio::test]
async fn an_internal_mark_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let input = InputId::new("in-queued-board");
    {
        let host = host_at(dir.path()).await;
        mark_input(&host, &input, ExecutionOrigin::InternalBoard).unwrap();
        mark_input(&host, &InputId::new("in-person"), ExecutionOrigin::Person).unwrap();
        host.shutdown().await;
    }
    let host = host_at(dir.path()).await;
    let run = RunId::new("run-after-restart");
    bind(&host, &run, &[input]);
    assert_eq!(run_sink(&host, &run), ReplySink::InternalBoard);
    assert!(!may_send(&host, &run, NotifyKind::Result));
    host.shutdown().await;
}
