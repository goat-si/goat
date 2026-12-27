use super::super::dialog_lifecycle_tests::{pumped, test_session};
use super::*;

/// OmO says done as soon as a monitor fired and starts the wake's turn later (goat2-releases#4), so
/// the process is kept until that turn, or until none can come any more. The monitor can also fire
/// just before the turn that started it ends.
#[tokio::test(start_paused = true)]
async fn work_that_ended_leaves_time_for_its_wake() {
    let monitor = json!({"state":"waiting_background","seq":4});
    let done = json!({"state":"done","seq":5});
    for (in_turn, wakes) in [(false, false), (false, true), (true, false), (true, true)] {
        let (session, _outbound) = test_session();
        let mut state = session.shared.lock().await;
        state.turn = in_turn.then(|| "turn".into());
        state.record_owed(OwedWork::from_lifecycle(&monitor));
        drop(state);
        assert!(session.flags.needs_process());
        let mut state = session.shared.lock().await;
        state.record_owed(OwedWork::from_lifecycle(&done));
        drop(state);
        session.shared.lock().await.turn = None;
        assert!(!session.has_pending_background_work(), "nothing runs");
        tokio::time::advance(lifecycle::WAKE_GRACE - Duration::from_millis(1)).await;
        assert!(session.flags.needs_process(), "the wake can come");
        if wakes {
            session.shared.lock().await.wake = Some(("wake".into(), vec![]));
            session.shared.lock().await.wake = None;
        } else {
            tokio::time::advance(Duration::from_millis(1)).await;
        }
        assert!(
            !session.flags.needs_process(),
            "in_turn={in_turn} wakes={wakes}"
        );
        session.shutdown().await;
    }
}

/// An ordinary stop returns before the pump has read the end of the engine's output. The work the
/// engine was known to have no longer holds it from the start of that stop.
#[tokio::test]
async fn a_stopped_engine_is_not_needed_before_its_end_is_read() {
    // No pump runs here, so the end is never read.
    let (session, _outbound) = test_session();
    let monitor = json!({"state":"waiting_background","seq":4});
    let mut state = session.shared.lock().await;
    state.record_owed(OwedWork::from_lifecycle(&monitor));
    drop(state);
    assert!(session.has_pending_background_work());
    assert!(session.flags.needs_process());

    session.shutdown().await;
    assert!(!session.shared.lock().await.exited, "the end was not read");
    assert!(!session.has_pending_background_work());
    assert!(!session.background_work_now().await);
}

/// A start Pi refuses after activity leaves that activity running without GOAT's turn. It holds the
/// process only until it settles, and not at all when it had settled before the refusal and
/// nothing started since.
#[tokio::test]
async fn activity_a_refused_start_leaves_behind_holds_the_process_until_it_settles() {
    let started = json!({"type":"agent_start"});
    let settled = json!({"type":"agent_settled"});
    for (before, still_running) in [
        (vec![], true),
        (vec![&settled], false),
        (vec![&settled, &started], true),
    ] {
        let (session, _outbound) = test_session();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            session.events.clone(),
            session.client.clone(),
        ));
        let refused = json!({"type":"response","id":"start","success":false,"error":"refused"});
        let start = PendingPrompt::Start(None);
        let mut state = session.shared.lock().await;
        state.pending_prompts.insert("start".into(), start);
        drop(state);
        assert!(session.has_pending_background_work());

        for record in before {
            in_tx.send(Inbound::Record(record.clone())).unwrap();
        }
        in_tx.send(Inbound::Record(refused)).unwrap();
        pumped(&session, &in_tx).await;
        drop(session.shared.lock().await);
        assert_eq!(session.has_pending_background_work(), still_running);

        in_tx.send(Inbound::Record(settled.clone())).unwrap();
        pumped(&session, &in_tx).await;
        drop(session.shared.lock().await);
        assert!(!session.has_pending_background_work());
        drop(in_tx);
        task.await.unwrap();
        session.shutdown().await;
    }
}
