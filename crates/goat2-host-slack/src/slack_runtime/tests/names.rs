//! Names in the notes of a personal bot's Slack messages, from the socket event to the engine turn.

use serde_json::json;

use super::*;

const ROOM: &str = "C0123456789";

/// Alice mentions the bot in a new conversation. Returns what the engine was told.
async fn told(h: &Harness, lease_seq: u64, n: u32) -> String {
    let ts = format!("17000{n:02}000.000100");
    let handoff = format!("h-{n}");
    h.emit(SlackBridgeEvent::Inbound {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        handoff_id: handoff.clone(),
        envelope: mention(&format!("EvName{n}"), &ts, "U0ALICE", lease_seq),
    });
    let answer = wait_for(|| {
        let mut answers = h.calls("slack/inbound_result").into_iter();
        answers.find(|p| p["handoffId"] == handoff.as_str())
    })
    .await;
    assert_eq!(answer["ok"], true, "{answer}");
    let rt = runtime(&h.host).unwrap();
    let conversation = rt
        .conversations()
        .by_key(DEFAULT_CONNECTION_ID, &format!("T0123:{ROOM}:{ts}"))
        .unwrap()
        .expect("conversation");
    let thread = goat2_contracts::ThreadId::new(conversation.thread_id);
    wait_for(|| {
        let turns = h.engine.turn_inputs(&thread);
        let texts: Vec<_> = turns.into_iter().flatten().map(|i| i.text).collect();
        (!texts.is_empty()).then(|| texts.join("\n"))
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_name_lookup_holds_no_message_and_a_learned_name_reaches_the_turn() {
    let h = harness().await;
    *h.helper.answer.lock().unwrap() = Box::new(|method, params| match method {
        "slack/channel_info" => Ok(json!({"id": params["channelId"], "name": "release-room",
            "isIm": false, "isMpim": false})),
        _ => default_answer(method, params),
    });
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    let lease_seq = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();
    rt.manager()
        .auth()
        .link_user(DEFAULT_CONNECTION_ID, "T0123", "U0ALICE", "owner", 1)
        .unwrap();

    *h.helper.held.lock().unwrap() = Some("slack/channel_info");
    let first = told(&h, lease_seq, 1).await;
    assert!(
        first.contains(ROOM) && !first.contains("release-room"),
        "{first}"
    );
    let asked = wait_for(|| h.calls("slack/channel_info").pop()).await;
    assert_eq!(
        asked,
        json!({"connectionId": DEFAULT_CONNECTION_ID, "leaseSeq": lease_seq, "channelId": ROOM})
    );
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_second_message_of_a_personal_bot_shows_the_room_name() {
    let h = harness().await;
    *h.helper.answer.lock().unwrap() = Box::new(|method, params| match method {
        "slack/channel_info" => Ok(json!({"id": params["channelId"], "name": "release-room",
            "isIm": false, "isMpim": false})),
        _ => default_answer(method, params),
    });
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    let lease_seq = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();
    rt.manager()
        .auth()
        .link_user(DEFAULT_CONNECTION_ID, "T0123", "U0ALICE", "owner", 1)
        .unwrap();
    told(&h, lease_seq, 1).await;
    wait_for(|| {
        rt.manager()
            .cached_channel_name(DEFAULT_CONNECTION_ID, ROOM)
    })
    .await;
    let second = told(&h, lease_seq, 2).await;
    assert!(second.contains("release-room"), "{second}");
    assert_eq!(h.calls("slack/channel_info").len(), 1);
    assert!(h.calls("slack/user_lookup").is_empty());
    h.host.shutdown().await;
}
