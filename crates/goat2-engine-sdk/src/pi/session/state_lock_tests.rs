use super::super::dialog_lifecycle_tests::{pumped, test_session};
use super::*;

/// OmO says done as soon as a monitor fired and starts the wake's turn seconds later
/// (goat2-releases#4), so the process is kept until that turn, or until none can come any more.
#[tokio::test(start_paused = true)]
async fn work_that_ends_between_turns_leaves_time_for_its_wake() {
    let monitor = json!({"state":"waiting_background","seq":4});
    let done = json!({"state":"done","seq":5});
    for wakes in [false, true] {
        let (session, _outbound) = test_session();
        let mut state = session.shared.lock().await;
        state.turn = None;
        state.record_owed(OwedWork::from_lifecycle(&monitor));
        drop(state);
        assert!(session.has_pending_background_work());
        session
            .shared
            .lock()
            .await
            .record_owed(OwedWork::from_lifecycle(&done));
        tokio::time::advance(lifecycle::WAKE_GRACE - Duration::from_millis(1)).await;
        assert!(session.has_pending_background_work(), "the wake can come");
        if wakes {
            // The wake's turn takes over and ends.
            session.shared.lock().await.turn = Some("wake".into());
            session.shared.lock().await.turn = None;
        } else {
            tokio::time::advance(Duration::from_millis(1)).await;
        }
        assert!(!session.has_pending_background_work(), "wakes={wakes}");
        session.shutdown().await;
    }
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
