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
        tokio::time::sleep(Duration::from_millis(50)).await;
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
    mark_input(&host, &board, ExecutionOrigin::InternalBoard);
    watch(&host, &thread, &person, ReceiptLang::Ko);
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

/// An owed reply waiting for a worker survives a restart and waits until the worker reports.
#[tokio::test]
async fn an_owed_reply_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let thread = {
        let host = host_at(dir.path()).await;
        let thread = bot_thread(&host);
        host.shutdown().await;
        thread
    };
    let mut book = ReplyObligations::default();
    let worker = ThreadId::new("thr_worker_waiting");
    book.open(
        &thread,
        &InputId::new("in-1"),
        "en",
        [worker.clone()].into(),
        1,
    );
    book.save(&dir.path().join(OBLIGATIONS_FILE)).unwrap();
    let host = host_at(dir.path()).await;
    assert_eq!(owed(&host, &thread), 1, "read back after the restart");
    // Not due while its worker runs: no wake, nothing delivered.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(owed(&host, &thread), 1);
    work_finished(&host, &worker);
    eventually("delivered once its worker reported", || {
        owed(&host, &thread) == 0
    })
    .await;
    host.shutdown().await;
}

fn accepted_from(input: &str, sender: &ThreadId) -> goat2_contracts::LogLine {
    let event = serde_json::json!({
        "type": "input.accepted",
        "inputId": input,
        "from": { "kind": "system" },
        "mode": serde_json::to_value(goat2_contracts::InputMode::Followup).unwrap(),
        "text": "status?",
        "clientRequestId": input,
        "senderThreadId": sender,
    });
    goat2_contracts::LogLine::new(
        1,
        "2026-12-15T00:00:00Z",
        serde_json::from_value(event).unwrap(),
    )
}

/// Bot-to-bot: a message from another bot's thread makes the run that takes it internal; one
/// from the same bot's own threads or from no bot does not.
#[tokio::test]
async fn a_message_from_another_bot_runs_internal() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_at(dir.path()).await;
    let main = host.bots_snapshot()[0].clone();
    let other = crate::bot::registry::create_bot(
        &host,
        "Planner".into(),
        "Plan".into(),
        main.face.clone(),
        main.default_model_selection.clone(),
        goat2_contracts::BotRole::Member,
    )
    .unwrap();
    let thread = main.session_thread_id.clone();
    super::super::observed(
        &host,
        &thread,
        &[accepted_from("in-other", &other.session_thread_id)],
    );
    super::super::observed(&host, &thread, &[accepted_from("in-self", &thread)]);
    super::super::observed(
        &host,
        &thread,
        &[accepted_from("in-worker", &ThreadId::new("thr_not_a_bot"))],
    );
    let (a, b, c) = (
        RunId::new("r-other"),
        RunId::new("r-self"),
        RunId::new("r-worker"),
    );
    bind(&host, &a, &[InputId::new("in-other")]);
    bind(&host, &b, &[InputId::new("in-self")]);
    bind(&host, &c, &[InputId::new("in-worker")]);
    assert_eq!(run_sink(&host, &a), ReplySink::InternalBoard);
    assert_eq!(run_sink(&host, &b), ReplySink::UserChat);
    assert_eq!(run_sink(&host, &c), ReplySink::UserChat);
    host.shutdown().await;
}
