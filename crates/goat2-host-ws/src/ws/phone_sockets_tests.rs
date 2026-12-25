//! A phone's newer socket and its older ones (phone_sockets.rs), on real phone sockets of one router.
use super::*;

/// A challenged phone has a third of this to answer.
const SILENCE: Duration = Duration::from_secs(15);

async fn another_socket(first: &Socket) -> Socket {
    let addr = match first.get_ref() {
        tokio_tungstenite::MaybeTlsStream::Plain(tcp) => tcp.peer_addr().unwrap(),
        _ => unreachable!(),
    };
    let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    let hello: serde_json::Value =
        serde_json::from_str(&socket.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(hello["type"], "phone_hello");
    socket
}

/// Two sockets of the paired phone on one router, the older first.
async fn two_sockets() -> (
    Socket,
    Socket,
    Arc<Phones>,
    tokio::task::JoinHandle<()>,
    tempfile::TempDir,
) {
    let (older, _, server, tmp, _, phones) = phone_socket_with(
        WsOptions {
            phone_answer_wait: SILENCE,
            ..WsOptions::default()
        },
        PhoneServices::default(),
        Arc::new(Phones::in_memory()),
        Client::Paired(vec!["orchestration:read".into()]),
    )
    .await;
    let newer = another_socket(&older).await;
    (older, newer, phones, server, tmp)
}

/// Answers the next ping. The heartbeat is 30 s away: this one is the question.
async fn answer_ping(socket: &mut Socket) {
    let frame = tokio::time::timeout(LONG, socket.next())
        .await
        .expect("a ping")
        .unwrap()
        .unwrap();
    let ping: serde_json::Value = serde_json::from_str(&frame.into_text().unwrap()).unwrap();
    assert_eq!(ping["type"], "ping");
    send(socket, json!({"type":"pong","at":ping["at"]})).await;
}

/// The second of three sockets says nothing. Its end shows that the time to answer has passed, for the first one too,
/// which was asked before it.
#[tokio::test]
async fn an_older_socket_that_answers_outlives_a_silent_one() {
    let (mut older, mut silent, phones, server, _tmp) = two_sockets().await;
    answer_ping(&mut older).await;
    let mut newest = another_socket(&older).await;
    // Any message is an answer. A phone that measures the link says this one at that moment.
    send(
        &mut older,
        json!({"type":"client_ping","id":1,"clientTsMs":1}),
    )
    .await;
    let mut kinds = Vec::new();
    while kinds.len() < 2 {
        let frame = tokio::time::timeout(LONG, older.next()).await.unwrap();
        let frame: serde_json::Value =
            serde_json::from_str(&frame.unwrap().unwrap().into_text().unwrap()).unwrap();
        kinds.push(frame["type"].as_str().unwrap().to_owned());
    }
    kinds.sort();
    assert_eq!(kinds, ["client_pong", "ping"]);
    send(
        &mut older,
        json!({"type":"client_ping","id":2,"clientTsMs":2}),
    )
    .await;
    tokio::time::timeout(LONG, async {
        while let Some(Ok(frame)) = silent.next().await {
            assert!(frame.into_text().unwrap().contains("\"ping\""));
        }
    })
    .await
    .expect("the silent socket is still open");
    let pong = tokio::time::timeout(LONG, next_frame(&mut older))
        .await
        .unwrap();
    assert_eq!(
        (&pong["type"], &pong["id"]),
        (&json!("client_pong"), &json!(2))
    );
    for socket in [&mut older, &mut newest] {
        send(socket, json!({"type":"transport_negotiate","offer":[]})).await;
        let reply = tokio::time::timeout(LONG, next_frame(socket))
            .await
            .unwrap();
        assert_eq!(reply["type"], "transport_negotiated");
    }
    assert!(phones.rows().iter().any(|row| row.connected));
    server.abort();
}

#[tokio::test]
async fn an_older_socket_that_never_answers_is_closed_and_the_newer_one_stays() {
    let (mut older, mut newer, _phones, server, _tmp) = two_sockets().await;
    let ping = tokio::time::timeout(LONG, older.next())
        .await
        .expect("a ping")
        .unwrap()
        .unwrap();
    assert!(ping.into_text().unwrap().contains("\"ping\""));
    // The phone's end stays open and says nothing, as after a lost network. The 90 s of silence that would end it anyway are
    // far past LONG.
    let end = tokio::time::timeout(LONG, older.next())
        .await
        .expect("the older socket is still open");
    assert!(
        !matches!(end, Some(Ok(ref message)) if message.is_text()),
        "{end:?}"
    );
    send(&mut newer, json!({"type":"transport_negotiate","offer":[]})).await;
    let reply = tokio::time::timeout(LONG, next_frame(&mut newer))
        .await
        .unwrap();
    assert_eq!(reply["type"], "transport_negotiated");
    server.abort();
}
