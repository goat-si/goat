//! P4-B serve-first startup: a host answers reads while its restart recovery runs
//! (`ListenerReady`); new runs and UI commands wait for recovery to open the startup barrier
//! (`OperationalReady`), and a recovery that fails keeps them closed, so an interrupted turn is never
//! lost or run twice.

use super::*;
use goat2_contracts::{CommandValue, InputId};
use goat2_host::core::sched::Priority;
use goat2_host_kit::startup::StartupPhase;

/// First generation: a running turn and one follow-up queued behind it, then a crash.
fn queued_behind_a_crash(path: std::path::PathBuf) -> (ThreadId, InputId) {
    first_generation(path, |t| {
        Box::pin(async move {
            let id = start_user_thread(&t, "sb-start", Some("first")).await;
            eventually("turn running", || running(&t, &id)).await;
            let value = send(
                &t,
                &id,
                "sb-queued",
                "queued follow-up",
                InputMode::Followup,
            )
            .await;
            let queued = value.input_id.unwrap();
            eventually("follow-up queued", || is_queued(&t, &id, &queued)).await;
            (id, queued)
        })
    })
}

fn is_queued(t: &T, id: &ThreadId, input: &InputId) -> bool {
    t.host
        .store()
        .fold(id)
        .is_some_and(|fold| fold.queued_inputs.iter().any(|q| &q.input_id == input))
}

/// The next generation opened as the server opens it: recovery begun, `Host::start` not run yet.
fn open_recovering(path: &std::path::Path) -> (T, Vec<ThreadId>) {
    let (store, report) = LaneAStore::open(path).unwrap();
    let settled = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let fake = FakeEngine::new(manual());
    let stall = StallRecorder::open(path).unwrap();
    let host = Host::open(
        opts(path, 2),
        Arc::new(store),
        Arc::new(fake.clone()),
        stall,
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    let sched = host.scheduler();
    sched.startup.begin(Box::new(sched.hold_new_runs()));
    let t = T {
        host,
        fake,
        _dir: None,
    };
    (t, settled)
}

/// The UI resending the queued follow-up after it lost the reply (same key, same arguments).
fn resend(
    t: &T,
    id: &ThreadId,
) -> tokio::task::JoinHandle<Result<CommandValue, goat2_contracts::CommandError>> {
    let host = t.host.clone();
    let frame = ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r-sb-queued-again".into(),
        client_request_id: "sb-queued".into(),
        thread_id: id.clone(),
        text: "queued follow-up".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    };
    tokio::spawn(async move { host.command(frame).await })
}

fn accepted_for(t: &T, id: &ThreadId, key: &str) -> usize {
    events(t, id)
        .iter()
        .filter(|e| matches!(e, LogEvent::InputAccepted(i) if i.client_request_id == key))
        .count()
}

fn turns_with(t: &T, id: &ThreadId, input: &InputId) -> usize {
    turns(t, id)
        .iter()
        .filter(|ids| ids.iter().any(|i| i == input.as_str()))
        .count()
}

/// P4-B (a) and (b): while recovery runs, cards and thread logs read as usual, no new run is
/// admitted and a command waits; once recovery opens the barrier the resend is answered from the
/// rebuilt dedupe table (never a second input) and the queued follow-up runs once.
#[tokio::test]
async fn reads_answer_while_recovering_and_runs_and_commands_wait_for_the_barrier() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (id, queued) = queued_behind_a_crash(path.clone());
    let (t, settled) = open_recovering(&path);

    assert_eq!(t.host.scheduler().startup.phase(), StartupPhase::Recovering);
    let card = WsHost::store(&t.host)
        .card(&id)
        .expect("a card reads while recovering");
    assert_eq!(t.host.serve_snapshot_card(card).0.id, id);
    assert!(
        !WsHost::store(&t.host)
            .read_after(&id, 0)
            .unwrap()
            .is_empty()
    );
    assert!(
        !t.host.scheduler().admits_new_run(Priority::Human),
        "new runs are held"
    );

    let again = resend(&t, &id);
    let barrier = &t.host.scheduler().startup;
    eventually("the resend waits for recovery", || barrier.waiting() == 1).await;
    assert!(
        !again.is_finished(),
        "a command is not answered before recovery"
    );
    assert!(turns(&t, &id).is_empty(), "nothing runs before recovery");

    t.host.start(&settled).await.unwrap();
    assert_eq!(
        t.host.scheduler().startup.phase(),
        StartupPhase::Operational
    );
    let reply = again
        .await
        .unwrap()
        .expect("the resend is answered after recovery");
    assert_eq!(
        reply.input_id.as_ref(),
        Some(&queued),
        "answered from the log"
    );
    eventually("the queued follow-up runs", || {
        turns_with(&t, &id, &queued) == 1
    })
    .await;
    assert_eq!(
        accepted_for(&t, &id, "sb-queued"),
        1,
        "the resend added no input"
    );
    assert_eq!(turns_with(&t, &id, &queued), 1);
    drop(keep);
}

/// P4-B (b): a recovery that fails keeps the barrier closed: the queued follow-up stays queued and
/// never runs, and commands are refused with the recovery error.
#[tokio::test]
async fn a_failed_recovery_keeps_queued_runs_and_commands_closed() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (id, queued) = queued_behind_a_crash(path.clone());
    // A file where the bot profiles live: loading the bots cannot make the main bot again.
    std::fs::remove_dir_all(path.join("bots")).unwrap();
    std::fs::write(path.join("bots"), b"not a folder").unwrap();
    let (t, settled) = open_recovering(&path);

    t.host.start(&settled).await.expect_err("recovery fails");
    let StartupPhase::Failed { error } = t.host.scheduler().startup.phase() else {
        panic!(
            "the barrier failed closed: {:?}",
            t.host.scheduler().startup.phase()
        );
    };
    assert!(error.starts_with("recovery: "), "{error}");
    let refused = resend(&t, &id)
        .await
        .unwrap()
        .expect_err("a write is refused");
    assert_eq!(refused.message, error);
    assert!(
        !t.host.scheduler().admits_new_run(Priority::Human),
        "new runs stay held"
    );
    assert!(is_queued(&t, &id, &queued), "the follow-up stays queued");
    assert!(turns(&t, &id).is_empty(), "nothing ran");
    assert_eq!(accepted_for(&t, &id, "sb-queued"), 1);
    drop(keep);
}

/// P4-B: recovery starts the inbox feed, after the listener answers, so a subscribe_inbox sent
/// while recovery runs is neither refused nor answered before it (settings read meanwhile), and
/// it gets the list once recovery ran.
#[tokio::test]
async fn subscribe_inbox_while_recovering_gets_the_list_once_recovery_ran() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    let keep = tempfile::tempdir().unwrap();
    let (t, settled) = open_recovering(keep.path());
    let url = serve_cards(&t.host).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    for frame in [
        serde_json::json!({"type":"subscribe_inbox","subId":"in"}),
        serde_json::json!({"type":"subscribe_settings","subId":"probe"}),
    ] {
        ws.send(Message::text(frame.to_string())).await.unwrap();
    }
    loop {
        let frame = next_frame(&mut ws).await;
        assert_ne!(
            frame["subId"], "in",
            "nothing for the inbox while recovering: {frame}"
        );
        if frame["subId"] == "probe" {
            break;
        }
    }
    let barrier = &t.host.scheduler().startup;
    eventually("the inbox subscription waits for recovery", || {
        barrier.waiting() == 1
    })
    .await;
    assert_eq!(barrier.phase(), StartupPhase::Recovering);

    t.host.start(&settled).await.unwrap();
    let inbox = loop {
        let frame = next_frame(&mut ws).await;
        if frame["subId"] == "in" {
            break frame;
        }
    };
    assert_eq!(inbox["type"], "inbox", "{inbox}");
    assert_eq!(inbox["items"], serde_json::json!([]), "{inbox}");
    drop(keep);
}
