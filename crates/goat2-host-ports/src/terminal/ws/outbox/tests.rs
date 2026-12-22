use std::time::Duration;

use serde_json::json;

use super::*;

const WHOLE: usize = usize::MAX;

fn output(sub: &str, position: u64, len: usize) -> TerminalOutFrame {
    TerminalOutFrame::Output {
        sub_id: sub.into(),
        terminal_id: "t1".into(),
        epoch: 1,
        position,
        seq: position,
        gap: false,
        reset: false,
        data: vec![b'x'; len],
    }
}

fn label((frame, _): TaggedTerminal) -> (String, u64) {
    match frame {
        TerminalOutFrame::Output {
            sub_id, position, ..
        } => (sub_id, position),
        TerminalOutFrame::Json(value) => (value["type"].as_str().unwrap_or("").to_owned(), 0),
    }
}

async fn waits(send: impl Future<Output = bool>) -> bool {
    tokio::time::timeout(Duration::from_millis(20), send)
        .await
        .is_err()
}

#[tokio::test]
async fn an_echo_is_next_while_another_terminal_replays_history() {
    let (outbox, mut rx) = outbox(Limits::default());
    let (flood, typing) = (outbox.subscription(), outbox.subscription());
    for i in 0..4 {
        assert!(flood.send((output("flood", i, 64 << 10), None)).await);
    }
    assert!(waits(flood.send((output("flood", 4, 64 << 10), None))).await);
    assert!(typing.send((output("typing", 100, 1), None)).await);
    assert_eq!(label(rx.recv(WHOLE).await.unwrap()), ("typing".into(), 100));
    assert_eq!(label(rx.recv(WHOLE).await.unwrap()), ("flood".into(), 0));
}

#[tokio::test]
async fn small_chunks_of_a_noisy_program_take_turns_with_an_echo() {
    let (outbox, mut rx) = outbox(Limits::default());
    let (noisy, typing) = (outbox.subscription(), outbox.subscription());
    for i in 0..SUBSCRIPTION_MAX_FRAMES as u64 {
        assert!(noisy.send((output("noisy", i, 1024), None)).await);
    }
    assert!(waits(noisy.send((output("noisy", 64, 1024), None))).await);
    assert!(typing.send((output("typing", 7, 1), None)).await);
    assert_eq!(label(rx.recv(WHOLE).await.unwrap()).0, "noisy");
    assert_eq!(label(rx.recv(WHOLE).await.unwrap()).0, "typing");
}

#[tokio::test]
async fn bulk_gets_one_turn_after_four_live_frames() {
    let (outbox, mut rx) = outbox(Limits::default());
    let (live, bulk) = (outbox.subscription(), outbox.subscription());
    for i in 0..10 {
        assert!(live.send((output("live", i, 1), None)).await);
    }
    for i in 0..3 {
        assert!(bulk.send((output("bulk", i, 64 << 10), None)).await);
    }
    let mut order = String::new();
    for _ in 0..13 {
        order.push(label(rx.recv(WHOLE).await.unwrap()).0.remove(0));
    }
    assert_eq!(order, "llllbllllbllb");
}

/// A snapshot in the bulk lane, output after it in the live lane and the exit keep their order.
#[tokio::test]
async fn one_subscription_never_changes_order_across_lanes() {
    let (outbox, mut rx) = outbox(Limits::default());
    let (one, other) = (outbox.subscription(), outbox.subscription());
    let sizes = [10, 64 << 10, 20, 30, 40 << 10, 5];
    for (i, len) in sizes.into_iter().enumerate() {
        assert!(one.send((output("one", i as u64, len), None)).await);
        assert!(other.send((output("other", i as u64, 1), None)).await);
    }
    let exit = json!({"type": "terminal_exited"});
    assert!(one.send((TerminalOutFrame::Json(exit), None)).await);
    let mut seen = Vec::new();
    for _ in 0..13 {
        let (sub, position) = label(rx.recv(WHOLE).await.unwrap());
        if sub != "other" {
            seen.push((sub, position));
        }
    }
    assert_eq!(seen.pop().unwrap().0, "terminal_exited");
    assert_eq!(
        seen.iter().map(|(_, p)| *p).collect::<Vec<_>>(),
        [0, 1, 2, 3, 4, 5]
    );
}

#[tokio::test]
async fn an_ended_subscription_frees_its_room_and_sends_nothing_more() {
    let (outbox, mut rx) = outbox(Limits {
        bulk: (128 << 10, 2),
        ..Limits::default()
    });
    let live = Arc::new(AtomicBool::new(true));
    let old = outbox.subscription();
    for i in 0..2 {
        assert!(
            old.send((output("old", i, 64 << 10), Some(live.clone())))
                .await
        );
    }
    live.store(false, Ordering::SeqCst);
    let new = outbox.subscription();
    let (sent, got) = tokio::join!(new.send((output("new", 9, 64 << 10), None)), rx.recv(WHOLE));
    assert!(sent);
    assert_eq!(label(got.unwrap()), ("new".into(), 9));
}

#[tokio::test]
async fn a_dropped_waiting_send_gives_its_place_back() {
    let (outbox, mut rx) = outbox(Limits {
        live: (LIVE_POOL_MAX_BYTES, 1),
        ..Limits::default()
    });
    let (a, b) = (outbox.subscription(), outbox.subscription());
    assert!(a.send((output("a", 0, 1), None)).await);
    assert!(waits(a.send((output("a", 1, 1), None))).await);
    assert_eq!(label(rx.recv(WHOLE).await.unwrap()), ("a".into(), 0));
    assert!(b.send((output("b", 0, 1), None)).await);
    assert_eq!(label(rx.recv(WHOLE).await.unwrap()), ("b".into(), 0));
}

#[tokio::test]
async fn both_ends_notice_when_the_other_is_gone() {
    let (outbox, rx) = outbox(Limits {
        live: (LIVE_POOL_MAX_BYTES, 1),
        ..Limits::default()
    });
    let sender = Arc::new(outbox.subscription());
    assert!(sender.send((output("a", 0, 1), None)).await);
    let waiting = tokio::spawn({
        let sender = sender.clone();
        async move { sender.send((output("a", 1, 1), None)).await }
    });
    tokio::task::yield_now().await;
    assert!(!sender.is_closed());
    drop(rx);
    assert!(!waiting.await.unwrap(), "a waiting send ends");
    assert!(sender.is_closed());

    let (outbox, mut rx) = super::outbox(Limits::default());
    let sender = outbox.subscription();
    drop(outbox);
    assert!(sender.send((output("a", 0, 1), None)).await);
    drop(sender);
    assert!(rx.recv(WHOLE).await.is_some());
    assert!(rx.recv(WHOLE).await.is_none());
}

#[tokio::test]
async fn output_above_the_asked_size_comes_in_parts_at_character_boundaries() {
    let (outbox, mut rx) = outbox(Limits::default());
    let sender = outbox.subscription();
    let text = "가나다";
    let frame = TerminalOutFrame::Output {
        sub_id: "s".into(),
        terminal_id: "t".into(),
        epoch: 1,
        position: 109,
        seq: 5,
        gap: true,
        reset: true,
        data: text.as_bytes().to_vec(),
    };
    assert!(sender.send((frame, None)).await);
    let mut parts = Vec::new();
    for _ in 0..3 {
        let TerminalOutFrame::Output {
            position,
            gap,
            reset,
            data,
            ..
        } = rx.recv(4).await.unwrap().0
        else {
            panic!("output");
        };
        parts.push((position, gap, reset, String::from_utf8(data).unwrap()));
    }
    assert_eq!(
        parts,
        [
            (103, true, true, "가".to_string()),
            (106, false, false, "나".to_string()),
            (109, false, false, "다".to_string()),
        ]
    );
}
