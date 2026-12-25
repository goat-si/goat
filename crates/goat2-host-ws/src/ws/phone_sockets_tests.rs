//! A phone's newer socket and its older ones (phone_sockets.rs), on real phone sockets of one router.
use super::*;

/// A challenged phone has a third of this to answer.
const SILENCE: Duration = Duration::from_secs(3);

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
    let addr = match older.get_ref() {
        tokio_tungstenite::MaybeTlsStream::Plain(tcp) => tcp.peer_addr().unwrap(),
        _ => unreachable!(),
    };
    let (mut newer, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    let hello: serde_json::Value =
        serde_json::from_str(&newer.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(hello["type"], "phone_hello");
    (older, newer, phones, server, tmp)
}

#[tokio::test]
async fn a_newer_socket_makes_the_host_ping_the_older_one_at_once() {
    let (mut older, mut newer, phones, server, _tmp) = two_sockets().await;
    // The heartbeat is 30 s away: this ping is the question.
    let frame = tokio::time::timeout(LONG, older.next())
        .await
        .expect("a ping")
        .unwrap()
        .unwrap();
    let ping: serde_json::Value = serde_json::from_str(&frame.into_text().unwrap()).unwrap();
    assert_eq!(ping["type"], "ping");
    send(&mut older, json!({"type":"pong","at":ping["at"]})).await;
    // Both are served.
    for socket in [&mut older, &mut newer] {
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
