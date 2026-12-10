//! Routine Slack conversation ends never wake the bot's own session (main DM): the result is
//! recorded there at no model cost, and the conversation answers in Slack.

use goat2_contracts::{ChildResultStatus, InputSource, LogEvent, ParentWakePolicy, ThreadId};

use super::{
    DEFAULT_CONNECTION_ID, SlackBridgeEvent, configure, handle_command, harness, mention, runtime,
    wait_for,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn three_routine_slack_conversations_never_wake_the_main_bot() {
    let h = harness().await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    let lease_seq = rt
        .running_lease(DEFAULT_CONNECTION_ID)
        .expect("bridge running");
    rt.manager()
        .auth()
        .link_user(DEFAULT_CONNECTION_ID, "T0123", "U0ALICE", "owner", 1)
        .unwrap();
    let main = h
        .host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.bot_id.as_str() == "goat")
        .unwrap()
        .session_thread_id;

    let mut threads = Vec::new();
    for n in 1..=3 {
        let ts = format!("1700000{n}00.000100");
        h.emit(SlackBridgeEvent::Inbound {
            connection_id: DEFAULT_CONNECTION_ID.into(),
            handoff_id: format!("h-{n}"),
            envelope: mention(&format!("EvQuiet{n}"), &ts, "U0ALICE", lease_seq),
        });
        let key = format!("T0123:C0123456789:{ts}");
        let conversation = wait_for(|| {
            rt.conversations()
                .by_key(DEFAULT_CONNECTION_ID, &key)
                .unwrap()
        })
        .await;
        let thread = ThreadId::new(conversation.thread_id);
        let parent = h.host.inner.store.card(&thread).unwrap().parent.unwrap();
        assert_eq!(parent.thread_id, main);
        assert_eq!(parent.wake_policy, ParentWakePolicy::EscalationOnly);
        assert!(
            thread
                .as_str()
                .starts_with(goat2_contracts::SLACK_CONVERSATION_THREAD_PREFIX)
        );
        threads.push(thread);
    }

    let main_events = || {
        h.host
            .inner
            .store
            .read_after(&main, 0)
            .unwrap()
            .into_iter()
            .map(|l| l.event)
            .collect::<Vec<_>>()
    };
    // Each conversation ran to a normal end and was recorded on the main session.
    wait_for(|| {
        let events = main_events();
        threads
            .iter()
            .all(|thread| {
                events.iter().any(|event| {
                    matches!(event,
                    LogEvent::ChildReported(r) if r.child_thread_id == *thread
                        && r.status == ChildResultStatus::Completed)
                })
            })
            .then_some(())
    })
    .await;
    let events = main_events();
    let wakes = events
        .iter()
        .filter(|event| {
            matches!(event,
            LogEvent::InputAccepted(input) if matches!(input.from, InputSource::Child { .. }))
        })
        .count();
    assert_eq!(wakes, 0, "a routine Slack end woke the main bot");
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, LogEvent::RunStarted(_))),
        "the main bot ran a model turn"
    );
    assert!(h.engine.turn_inputs(&main).is_empty());
    h.host.shutdown().await;
}
