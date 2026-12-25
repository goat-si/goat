//! A thread the phone opened goes ahead of the bulk frames queued before it (SN-H2b, lanes.rs), on a real phone socket.
use super::*;

/// Cards of threads with long titles: several times the limit.
const CARDS: usize = 900;

/// A phone at the limit on unconfirmed bytes, with most of its card sync still queued on the host.
struct Behind {
    socket: Socket,
    server: tokio::task::JoinHandle<()>,
    pings: Vec<serde_json::Value>,
    cards: usize,
    _tmp: tempfile::TempDir,
}

async fn behind_on_cards() -> Behind {
    let tmp = tempfile::tempdir().unwrap();
    let store = crate::store::LaneAStore::open_unsynced(tmp.path())
        .unwrap()
        .0;
    let created: goat2_contracts::LogLine = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/log_line/thread_created.json"
    ))
    .unwrap();
    let goat2_contracts::LogEvent::ThreadCreated(created) = created.event else {
        unreachable!()
    };
    for n in 0..CARDS {
        let mut thread = (*created).clone();
        thread.title = format!("{n} {}", "x".repeat(200));
        store
            .create(
                &goat2_contracts::ThreadId::from(format!("t{n}").as_str()),
                thread,
            )
            .unwrap();
    }
    let (mut socket, _, server, _, _) = phone_socket_on(
        Arc::new(store),
        WsOptions::default(),
        PhoneServices::default(),
        Arc::new(Phones::in_memory()),
        Client::Verified,
    )
    .await;
    send(
        &mut socket,
        json!({"type":"subscribe_cards","subId":"cards"}),
    )
    .await;
    let (mut bytes, mut cards, mut pings) = (0, 0, Vec::new());
    // At this many unconfirmed bytes the host writes nothing more, so the rest of the sync is queued there.
    while bytes < LIMIT {
        let (kind, frame, len) = read(&mut socket).await;
        if kind == "ping" {
            pings.push(frame);
        } else {
            assert_ne!(
                kind, "cards_caught_up",
                "the card sync is larger than the limit"
            );
            bytes += len;
            cards += usize::from(kind == "card_changed");
        }
    }
    Behind {
        socket,
        server,
        pings,
        cards,
        _tmp: tmp,
    }
}

async fn read(socket: &mut Socket) -> (String, serde_json::Value, usize) {
    let text = tokio::time::timeout(LONG, socket.next())
        .await
        .expect("the host stopped sending")
        .unwrap()
        .unwrap()
        .into_text()
        .unwrap();
    let frame: serde_json::Value = serde_json::from_str(&text).unwrap();
    (
        frame["type"].as_str().unwrap().to_owned(),
        frame,
        text.len(),
    )
}

async fn until(what: &str, done: impl Fn() -> bool) {
    tokio::time::timeout(LONG, async {
        while !done() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what} did not happen"));
}

impl Behind {
    /// Confirms everything read so far and reads on, answering pings, up to the first frame that is `last`. The
    /// frames before it, without pings.
    async fn frames_before(
        &mut self,
        last: impl Fn(&str, &serde_json::Value) -> bool,
    ) -> Vec<String> {
        for ping in std::mem::take(&mut self.pings) {
            send(&mut self.socket, json!({"type":"pong","at":ping["at"]})).await;
        }
        let mut before = Vec::new();
        loop {
            let (kind, frame, _) = read(&mut self.socket).await;
            if kind == "ping" {
                send(&mut self.socket, json!({"type":"pong","at":frame["at"]})).await;
            } else if last(&kind, &frame) {
                return before;
            } else {
                self.cards += usize::from(kind == "card_changed");
                before.push(kind);
            }
        }
    }

    /// The card sync still arrives whole.
    async fn assert_all_cards(mut self) {
        let _ = self
            .frames_before(|kind, _| kind == "cards_caught_up")
            .await;
        assert_eq!(self.cards, CARDS);
        self.server.abort();
    }
}

#[tokio::test]
async fn a_thread_opened_during_the_card_sync_comes_before_the_rest_of_the_cards() {
    let mut phone = behind_on_cards().await;
    send(
        &mut phone.socket,
        json!({"type":"subscribe_thread","subId":"thread","threadId":"t5","acceptBatches":true}),
    )
    .await;
    // The host has queued the whole replay before it asks for the thread's cursors.
    until("the thread's replay", || THREADS_REPLAYED.get() > 0).await;
    let before = phone
        .frames_before(|kind, _| kind == "thread_caught_up")
        .await;
    let cards = before
        .iter()
        .filter(|kind| kind.starts_with("card"))
        .count();
    assert_eq!(
        cards, 0,
        "{cards} card frames came before the opened thread"
    );
    phone.assert_all_cards().await;
}

#[tokio::test]
async fn a_message_sent_during_the_card_sync_is_answered_before_the_rest_of_the_cards() {
    let mut phone = behind_on_cards().await;
    send(&mut phone.socket, json!({"type":"send_input","reqId":"send","clientRequestId":"c1","threadId":"t5","text":"hi","mode":"followup"})).await;
    until("the command", || COMMANDS_RUN.get() > 0).await;
    let before = phone
        .frames_before(|kind, frame| kind == "command_result" && frame["reqId"] == "send")
        .await;
    assert_eq!(before, Vec::<String>::new());
    phone.assert_all_cards().await;
}

/// `client-ping/1` measures the link: its answer passes the limit and both queues, with nothing confirmed.
#[tokio::test]
async fn a_client_ping_is_answered_before_anything_queued() {
    let mut phone = behind_on_cards().await;
    send(
        &mut phone.socket,
        json!({"type":"transport_negotiate","offer":["client-ping/1"]}),
    )
    .await;
    send(
        &mut phone.socket,
        json!({"type":"client_ping","id":7,"clientTsMs":1_234}),
    )
    .await;
    let mut answers = Vec::new();
    while answers.len() < 2 {
        let (kind, frame, _) = read(&mut phone.socket).await;
        if kind == "ping" {
            phone.pings.push(frame);
        } else {
            answers.push(frame);
        }
    }
    assert_eq!(answers[0]["granted"], json!(["client-ping/1"]));
    assert_eq!(answers[1]["type"], "client_pong");
    assert_eq!(
        (&answers[1]["id"], &answers[1]["clientTsMs"]),
        (&json!(7), &json!(1_234))
    );
    phone.assert_all_cards().await;
}
