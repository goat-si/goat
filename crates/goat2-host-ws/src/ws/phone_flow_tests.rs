//! The limit on bytes a phone has not confirmed (SN-H2a, flow_marks.rs), on a real phone socket.
use super::*;
use crate::store::ThreadStore as _;
use tokio_tungstenite::tungstenite::Message;

const LINES: u64 = 40;
const LIMIT: usize = 128 * 1024;
/// One replay batch: the frame that crosses the limit still goes out whole.
const FRAME: usize = 80 * 1024;

/// A phone socket subscribed to a thread of about 640 KB.
async fn reading_phone(
    options: WsOptions,
) -> (Socket, tokio::task::JoinHandle<()>, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let store = crate::store::LaneAStore::open_unsynced(tmp.path())
        .unwrap()
        .0;
    let id = goat2_contracts::ThreadId::from("long");
    let created: goat2_contracts::LogLine = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/log_line/thread_created.json"
    ))
    .unwrap();
    let goat2_contracts::LogEvent::ThreadCreated(created) = created.event else {
        unreachable!()
    };
    store.create(&id, *created).unwrap();
    let events = (0..LINES)
        .map(|n| {
            let line: goat2_contracts::LogLine = serde_json::from_value(json!({
                "type":"item.completed","v":1,"seq":1,"at":"2026-12-23T00:00:00Z","runId":"r",
                "item": {
                    "id": format!("i{n}"), "threadId":"long","runId":"r","providerThreadId":null,
                    "providerTurnId":null,"nativeItemRef":null,"parentItemId":null,"ordinal":0,
                    "status":"completed","title":null,"startedAt":null,"completedAt":null,
                    "updatedAt":"2026-12-23T00:00:00Z","type":"assistant_message",
                    "messageId": format!("i{n}"), "text":"x".repeat(16_000), "streaming":false
                }
            }))
            .unwrap();
            line.event
        })
        .collect();
    store.append(&id, events).unwrap();
    let (mut socket, _, server, _, _) = phone_socket_on(
        Arc::new(store),
        options,
        PhoneServices::default(),
        Arc::new(Phones::in_memory()),
        Client::Verified,
    )
    .await;
    send(
        &mut socket,
        json!({"type":"subscribe_thread","subId":"s","threadId":"long","acceptBatches":true}),
    )
    .await;
    (socket, server, tmp)
}

async fn send(socket: &mut Socket, frame: serde_json::Value) {
    socket.send(Message::text(frame.to_string())).await.unwrap();
}

/// What a phone has read so far.
#[derive(Default)]
struct Seen {
    bytes: usize,
    lines: Vec<u64>,
    pings: Vec<serde_json::Value>,
    caught_up: bool,
}

impl Seen {
    /// Reads until the host has sent `at_least` bytes, however long a loaded machine takes, and then until nothing
    /// came for [QUIET]. Answers no ping.
    async fn read_until_stopped(&mut self, socket: &mut Socket, at_least: usize) {
        while self.bytes < at_least {
            assert!(self.next(socket, LONG, false).await, "{} bytes", self.bytes);
        }
        while self.next(socket, QUIET, false).await {}
    }

    /// Reads to the end of the replay.
    async fn read_all(&mut self, socket: &mut Socket, answer: bool) {
        while self.next(socket, LONG, answer).await {}
    }

    /// Reads one frame. False: the replay has ended, or nothing came for `wait`.
    async fn next(&mut self, socket: &mut Socket, wait: Duration, answer: bool) -> bool {
        if self.caught_up {
            return false;
        }
        let Ok(message) = tokio::time::timeout(wait, socket.next()).await else {
            return false;
        };
        let text = message.unwrap().unwrap().into_text().unwrap();
        let frame: serde_json::Value = serde_json::from_str(&text).unwrap();
        match frame["type"].as_str().unwrap() {
            "ping" if answer => send(socket, json!({"type":"pong","at":frame["at"]})).await,
            "ping" => self.pings.push(frame),
            kind => {
                self.bytes += text.len();
                self.caught_up = kind == "thread_caught_up";
                for line in frame["lines"].as_array().into_iter().flatten() {
                    self.lines.push(line["seq"].as_u64().unwrap());
                }
            }
        }
        true
    }

    fn assert_whole(&self) {
        assert!(self.caught_up);
        assert_eq!(self.lines, (1..=LINES + 1).collect::<Vec<u64>>());
    }
}

const QUIET: Duration = Duration::from_millis(700);
const LONG: Duration = Duration::from_secs(20);

#[tokio::test]
async fn a_phone_that_confirms_nothing_is_sent_about_the_limit_and_the_rest_once_it_answers() {
    let (mut socket, server, _tmp) = reading_phone(WsOptions::default()).await;
    let mut seen = Seen::default();
    seen.read_until_stopped(&mut socket, LIMIT).await;
    assert!(!seen.caught_up, "all {} bytes went out", seen.bytes);
    assert!(
        (LIMIT..LIMIT + FRAME).contains(&seen.bytes),
        "{} bytes unconfirmed",
        seen.bytes
    );
    // Answering only the first mark frees only what came before it.
    let mut pings = std::mem::take(&mut seen.pings).into_iter();
    let first = pings.next().expect("a mark to answer");
    let before = seen.bytes;
    send(&mut socket, json!({"type":"pong","at":first["at"]})).await;
    seen.read_until_stopped(&mut socket, before + 1).await;
    assert!(!seen.caught_up);
    assert!(seen.bytes > before, "an answer lets more out");
    assert!(seen.bytes < before + LIMIT + FRAME);
    // A pong that answers no mark (an old one, or one the host never sent) frees nothing.
    let stopped = seen.bytes;
    for at in [first["at"].clone(), json!("2026-12-23T00:00:00Z")] {
        send(&mut socket, json!({"type":"pong","at":at})).await;
    }
    seen.read_until_stopped(&mut socket, stopped).await;
    assert_eq!(seen.bytes, stopped);

    let owed: Vec<_> = pings.chain(std::mem::take(&mut seen.pings)).collect();
    for ping in owed {
        send(&mut socket, json!({"type":"pong","at":ping["at"]})).await;
    }
    seen.read_all(&mut socket, true).await;
    seen.assert_whole();
    server.abort();
}

#[tokio::test]
async fn while_the_limit_holds_the_phone_is_still_heard() {
    let (mut socket, server, _tmp) = reading_phone(WsOptions::default()).await;
    let mut seen = Seen::default();
    seen.read_until_stopped(&mut socket, LIMIT).await;
    assert!(!seen.caught_up);
    send(
        &mut socket,
        json!({"type":"transport_negotiate","offer":[]}),
    )
    .await;
    let reply = tokio::time::timeout(LONG, next_frame(&mut socket))
        .await
        .unwrap();
    assert_eq!(reply["type"], "transport_negotiated");
    server.abort();
}

#[tokio::test]
async fn a_phone_that_never_answers_still_gets_everything() {
    let (mut socket, server, _tmp) = reading_phone(WsOptions {
        phone_answer_wait: Duration::from_millis(300),
        ..WsOptions::default()
    })
    .await;
    let mut seen = Seen::default();
    seen.read_all(&mut socket, false).await;
    seen.assert_whole();
    assert!(!seen.pings.is_empty(), "it was asked");
    // The limit is gone for good: another whole replay comes without a stop or a mark.
    let mut again = Seen::default();
    send(
        &mut socket,
        json!({"type":"subscribe_thread","subId":"s2","threadId":"long","acceptBatches":true}),
    )
    .await;
    again.read_all(&mut socket, false).await;
    again.assert_whole();
    assert!(again.pings.is_empty(), "{:?}", again.pings);
    server.abort();
}

#[tokio::test]
async fn a_limit_of_zero_is_off() {
    let (mut socket, server, _tmp) = reading_phone(WsOptions {
        phone_unanswered_max_bytes: 0,
        ..WsOptions::default()
    })
    .await;
    let mut seen = Seen::default();
    seen.read_all(&mut socket, false).await;
    seen.assert_whole();
    assert!(seen.pings.is_empty());
    server.abort();
}

#[path = "phone_lane_tests.rs"]
mod lanes;
#[path = "phone_sockets_tests.rs"]
mod sockets;
