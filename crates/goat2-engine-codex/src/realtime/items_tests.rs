use super::*;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

fn flat(delta: &str) -> Value {
    json!({"method":"thread/realtime/transcript/delta",
           "params":{"threadId":"t","role":"user","delta":delta}})
}

async fn send(writer: &mut DuplexStream, frame: Value) {
    writer
        .write_all(format!("{frame}\n").as_bytes())
        .await
        .unwrap();
}

// Real stdio framing in memory. The server remains available after the handshake
// so a test can control exactly when each burst arrives.
async fn start(
    early: Vec<Value>,
) -> (
    Result<CodexRealtimeHandshake, CodexRealtimeError>,
    DuplexStream,
) {
    let (client, mut server) = tokio::io::duplex(128 * 1024);
    let (read, write) = tokio::io::split(client);
    let (conn, inbound) = Connection::start(write, read, None);
    let request = CodexRealtimeStartRequest {
        sdp_offer: "offer".into(),
        voice: None,
        model: None,
        prompt: None,
        voice_session_id: "v".into(),
        initial_items: vec![],
        client_version: "test".into(),
        sdp_timeout: Duration::from_secs(5),
    };
    let setup = async {
        let mut reader = BufReader::new(&mut server);
        for (method, result) in [
            ("initialize", json!({})),
            ("initialized", Value::Null),
            ("thread/start", json!({"thread":{"id":"t"}})),
            ("thread/realtime/listVoices", json!({"voices":{}})),
            ("thread/realtime/start", json!({})),
        ] {
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let frame: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(frame["method"], method);
            if !result.is_null() {
                send(reader.get_mut(), json!({"id":frame["id"],"result":result})).await;
            }
        }
        for event in early {
            send(reader.get_mut(), event).await;
        }
        send(
            reader.get_mut(),
            json!({"method":"thread/realtime/sdp","params":{"threadId":"t","sdp":"answer"}}),
        )
        .await;
    };
    let (result, ()) = tokio::join!(
        CodexRealtimeBridge::start_on_connection(conn, inbound, request),
        setup
    );
    (result, server)
}

#[tokio::test]
async fn early_flat_transcript_survives_sdp_in_wire_order() {
    let (result, mut server) = start(vec![flat("one"), flat(" ")]).await;
    let mut handshake = result.unwrap();
    send(&mut server, flat("two")).await;
    drop(server);
    for expected in ["one", " ", "two"] {
        assert_eq!(
            handshake.events.recv().await,
            Some(RealtimeNotification::TranscriptDelta {
                thread_id: "t".into(),
                role: "user".into(),
                delta: expected.into()
            })
        );
    }
}

#[tokio::test]
async fn overflow_before_sdp_fails_the_handshake() {
    let (result, _) = start(vec![flat("a"); 65]).await;
    assert!(
        matches!(result, Err(CodexRealtimeError::RealtimeError(message)) if message.contains("overflow"))
    );
}

#[tokio::test]
async fn overflow_after_sdp_is_terminal_and_explicit() {
    let (result, mut server) = start(vec![]).await;
    let mut handshake = result.unwrap();
    for _ in 0..66 {
        send(&mut server, flat("a")).await;
    }
    drop(server);
    // Wait for the pump to finish before draining, so the receiver really lags.
    (&mut handshake.bridge.pump_task).await.unwrap();
    for _ in 0..64 {
        assert!(matches!(
            handshake.events.recv().await,
            Some(RealtimeNotification::TranscriptDelta { .. })
        ));
    }
    assert!(
        matches!(handshake.events.recv().await, Some(RealtimeNotification::Error { message, .. }) if message.contains("overflow"))
    );
    assert_eq!(handshake.events.recv().await, None);
}

fn item(phase: &str, id: &str, mut body: Value) -> Value {
    body["id"] = json!(id);
    body["realtimeSessionId"] = json!("session");
    json!({"method":format!("thread/realtime/item/{phase}"),"params":{"threadId":"t","item":body}})
}

fn delta(id: &str, text: &str) -> Value {
    json!({"method":"thread/realtime/item/transcript/delta",
           "params":{"threadId":"t","itemId":id,"delta":text}})
}

fn segment(role: &str, text: &str) -> Value {
    json!({"type":"transcriptSegment","role":role,"text":text})
}

fn voice(channel: &str, text: &str) -> Value {
    json!({"type":"frame","channels":{(channel):{"role":"assistant","text":text}}})
}

#[tokio::test]
async fn item_roles_and_family_survive_sdp_with_interleaving_and_replay() {
    let (result, mut server) = start(vec![
        item("started", "u", segment("user", "")),
        flat("ignored"),
        delta("u", "확"),
        item("started", "a", voice("voiceTranscript", "hello")),
    ])
    .await;
    let mut handshake = result.unwrap();
    let final_user = item("completed", "u", segment("user", "확인"));
    for frame in [
        delta("u", "인"),
        delta("a", " "),
        final_user.clone(),
        final_user,
        delta("u", "late"),
        item("completed", "a", voice("voice_transcript", "hello there")),
        item("completed", "b", segment("user", "확인")),
        json!({"method":"thread/realtime/transcript/done","params":{"threadId":"t","role":"user","text":"ignored"}}),
    ] {
        send(&mut server, frame).await;
    }
    drop(server);
    for (id, role, text, done) in [
        ("u", "user", "확", false),
        ("a", "assistant", "hello", false),
        ("u", "user", "인", false),
        ("a", "assistant", " ", false),
        ("u", "user", "확인", true),
        ("a", "assistant", "hello there", true),
        ("b", "user", "확인", true),
    ] {
        assert_eq!(
            handshake.events.recv().await,
            Some(RealtimeNotification::ItemTranscript {
                thread_id: "t".into(),
                item_id: id.into(),
                role: role.into(),
                text: text.into(),
                done
            })
        );
    }
    assert_eq!(handshake.events.recv().await, None);
}

#[tokio::test]
async fn unrelated_items_cannot_capture_the_family_or_forge_speech() {
    let mut foreign = item("started", "u", segment("user", "wrong thread"));
    foreign["params"]["threadId"] = json!("other");
    let (result, server) = start(vec![
        foreign,
        item(
            "started",
            "a",
            json!({"type":"turnInputAccepted","role":"user","text":"x"}),
        ),
        item("completed", "b", json!({"type":"bemItemPromoted"})),
        item("completed", "c", json!({"type":"sessionInputSaved"})),
        item(
            "completed",
            "d",
            json!({"type":"frame","channels":{"other":{}}}),
        ),
        delta("a", "unknown"),
        flat("ok"),
        item("completed", "u", segment("user", "ok")),
    ])
    .await;
    let mut handshake = result.unwrap();
    drop(server);
    assert!(
        matches!(handshake.events.recv().await, Some(RealtimeNotification::TranscriptDelta{delta,..}) if delta == "ok")
    );
    assert_eq!(handshake.events.recv().await, None);
}

#[tokio::test]
async fn provider_error_and_close_are_both_forwarded() {
    let (result, mut server) = start(vec![]).await;
    let mut handshake = result.unwrap();
    send(
        &mut server,
        json!({"method":"thread/realtime/error","params":{"threadId":"t","message":"example"}}),
    )
    .await;
    send(
        &mut server,
        json!({"method":"thread/realtime/closed","params":{"threadId":"t","reason":"end"}}),
    )
    .await;
    drop(server);
    assert!(
        matches!(handshake.events.recv().await, Some(RealtimeNotification::Error {message,..}) if message == "example")
    );
    assert!(
        matches!(handshake.events.recv().await, Some(RealtimeNotification::Closed {reason:Some(reason),..}) if reason == "end")
    );
}

#[tokio::test]
async fn full_queue_still_preserves_close() {
    // The pump outlives the close, so the consumer still learns when the child is gone.
    let (result, mut server) = start(vec![flat("a"); 64]).await;
    let mut handshake = result.unwrap();
    send(
        &mut server,
        json!({"method":"thread/realtime/closed","params":{"threadId":"t","reason":"end"}}),
    )
    .await;
    drop(server);
    (&mut handshake.bridge.pump_task).await.unwrap();
    for _ in 0..64 {
        assert!(matches!(
            handshake.events.recv().await,
            Some(RealtimeNotification::TranscriptDelta { .. })
        ));
    }
    assert!(matches!(
        handshake.events.recv().await,
        Some(RealtimeNotification::Closed { .. })
    ));
}

#[tokio::test]
async fn reader_bounds_backlog_before_the_pump_runs() {
    let (client, mut server) = tokio::io::duplex(128 * 1024);
    let (read, write) = tokio::io::split(client);
    let (conn, mut inbound) = Connection::start(write, read, None);
    conn.attach_realtime("t").unwrap();
    for _ in 0..130 {
        send(&mut server, flat("a")).await;
    }
    drop(server);
    for _ in 0..128 {
        assert!(matches!(
            inbound.recv().await,
            Some(Inbound::Notification(Notification::Realtime(
                RealtimeNotification::TranscriptDelta { .. }
            )))
        ));
    }
    assert!(
        matches!(inbound.recv().await, Some(Inbound::Notification(Notification::Realtime(RealtimeNotification::Error {message,..}))) if message.contains("overflow"))
    );
    assert_eq!(inbound.recv().await, Some(Inbound::Closed));
}

#[tokio::test]
async fn append_speech_has_its_own_rpc_and_caches_only_method_not_found() {
    let (result, mut server) = start(vec![]).await;
    let bridge = result.unwrap().bridge;
    assert_eq!(
        crate::transport::deadline_for("thread/realtime/appendSpeech"),
        Some(Duration::from_secs(30))
    );
    for (reply, expected) in [
        (json!({"error":{"code":-32602,"message":"invalid"}}), None),
        (json!({"result":{}}), Some(true)),
        (
            json!({"error":{"code":-32601,"message":"unknown"}}),
            Some(false),
        ),
    ] {
        let respond = async {
            let mut line = String::new();
            BufReader::new(&mut server)
                .read_line(&mut line)
                .await
                .unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["method"], "thread/realtime/appendSpeech");
            assert_eq!(request["params"], json!({"threadId":"t","text":"notice"}));
            let mut response = reply;
            response["id"] = request["id"].clone();
            send(&mut server, response).await;
        };
        let (outcome, ()) = tokio::join!(bridge.append_speech("notice"), respond);
        match expected {
            Some(accepted) => assert_eq!(outcome.unwrap(), accepted),
            None => assert!(matches!(outcome, Err(CallError::Rpc(err)) if err.code == -32602)),
        }
    }
    drop(server);
    assert!(!bridge.append_speech("again").await.unwrap());
}

fn provider_error(message: &str) -> Value {
    json!({"method":"thread/realtime/error","params":{"threadId":"t","message":message}})
}

const SIDEBAND_404: &str = "unexpected status 404 Not Found: realtime websocket handshake failed";

#[tokio::test]
async fn sideband_failure_before_the_answer_is_an_event_and_the_call_starts() {
    let (result, _server) = start(vec![provider_error(SIDEBAND_404)]).await;
    let mut handshake = result.expect("media can flow without the sideband");
    assert_eq!(handshake.sdp_answer, "answer");
    assert!(
        matches!(handshake.events.recv().await, Some(RealtimeNotification::Error {message,..}) if message == SIDEBAND_404)
    );
}

#[tokio::test]
async fn another_error_before_the_answer_still_fails_the_start() {
    // A plain close without a sideband failure is final too.
    let closed =
        json!({"method":"thread/realtime/closed","params":{"threadId":"t","reason":"error"}});
    let (result, _server) = start(vec![closed]).await;
    assert!(matches!(
        result,
        Err(CodexRealtimeError::ClosedBeforeSdp(_))
    ));
    let (result, _server) = start(vec![provider_error("invalid session voice")]).await;
    assert!(
        matches!(result, Err(CodexRealtimeError::RealtimeError(message)) if message == "invalid session voice")
    );
}

#[tokio::test]
async fn a_close_after_the_sideband_failure_does_not_cut_the_wait_for_the_answer() {
    let closed =
        json!({"method":"thread/realtime/closed","params":{"threadId":"t","reason":"error"}});
    let (result, _server) = start(vec![provider_error(SIDEBAND_404), closed]).await;
    assert_eq!(
        result.expect("the answer may still come").sdp_answer,
        "answer"
    );
}

#[tokio::test]
async fn the_event_stream_ends_with_the_child_and_not_with_the_realtime_close() {
    let (result, mut server) = start(vec![]).await;
    let mut handshake = result.unwrap();
    send(
        &mut server,
        json!({"method":"thread/realtime/closed","params":{"threadId":"t","reason":"error"}}),
    )
    .await;
    assert!(matches!(
        handshake.events.recv().await,
        Some(RealtimeNotification::Closed { .. })
    ));
    // Nothing after the close is a realtime event, and the child is still alive.
    send(&mut server, flat("late")).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(200), handshake.events.recv())
            .await
            .is_err()
    );
    drop(server);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), handshake.events.recv())
            .await
            .expect("the child's end reaches the consumer"),
        None
    );
}
