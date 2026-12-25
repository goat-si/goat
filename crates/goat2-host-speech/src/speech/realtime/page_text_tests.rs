use super::*;
use crate::speech::realtime::{CodexRealtimeStarter, LiveVoiceError, StartedCodexSession};
use goat2_engine_codex::realtime::{CodexRealtimeError, CodexRealtimeStartRequest};

fn request(transport: LiveVoiceTransportKind) -> LiveVoiceSessionStartRequest {
    serde_json::from_value(json!({
        "mode": "thread_live", "transport": transport, "threadId": "a", "sdpOffer": SDP,
        "remoteAudio": true, "initialItems": [{"role": "user", "text": "words of a mail"}]
    }))
    .unwrap()
}

#[derive(Default)]
struct Codex(Mutex<Vec<usize>>);
#[async_trait]
impl CodexRealtimeStarter for Codex {
    fn is_available(&self) -> bool {
        true
    }
    async fn start(
        &self,
        request: CodexRealtimeStartRequest,
    ) -> Result<StartedCodexSession, CodexRealtimeError> {
        self.0.lock().unwrap().push(request.initial_items.len());
        Ok(StartedCodexSession {
            sdp_answer: SDP.into(),
            realtime_session_id: None,
            voices: vec![],
            bridge: None,
            events: None,
        })
    }
}

/// The chat of the call is allowed in every case here. The page also quotes the others.
#[tokio::test]
async fn text_a_page_writes_needs_every_chat_to_be_allowed() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    let port = Arc::new(TestPort::default());
    assert!(service.attach_live_action_port(port.clone()).is_ok());
    let codex = Arc::new(Codex::default());
    let voice = service.live_voice();
    voice.set_codex_starter(codex.clone());

    let codex_call = LiveVoiceTransportKind::CodexWebrtcV3Byos;
    for (refused, sent) in [(false, 1), (true, 0)] {
        port.page_refused.store(refused, Ordering::SeqCst);
        let call = voice
            .start_session(&service, request(codex_call))
            .await
            .unwrap();
        assert_eq!(
            codex.0.lock().unwrap().pop(),
            Some(sent),
            "the call itself works"
        );
        voice.stop_session(&call.session_id, "done").await.unwrap();
    }
    let openai = LiveVoiceTransportKind::ByokRealtime;
    let refused = voice.start_session(&service, request(openai)).await;
    assert!(matches!(refused, Err(LiveVoiceError::TransferBlocked)));
    let answer = reqwest::Client::new()
        .post(format!("{base}{}", v2::SESSIONS_PATH))
        .bearer_auth(service.ui_token())
        .json(&offer())
        .send()
        .await
        .unwrap();
    assert!(answer.status().is_client_error(), "{}", answer.status());
    assert_eq!(
        port.pages.lock().unwrap().as_slice(),
        [
            ("codex".to_owned(), true),
            ("codex".to_owned(), true),
            ("live-voice:openai".to_owned(), false),
            ("live-voice:openai".to_owned(), false)
        ]
    );
    service.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn an_openai_call_ends_when_a_chat_gets_data_it_may_not_have() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    let port = Arc::new(TestPort::default());
    assert!(service.attach_live_action_port(port.clone()).is_ok());
    let voice = service.live_voice();
    let openai = LiveVoiceTransportKind::ByokRealtime;
    let first = voice
        .start_session(&service, request(openai))
        .await
        .unwrap();
    let mut events = voice.get_session(&first.session_id).unwrap().subscribe();
    let second = begin(&base, &service).await;
    let mut ws = connect(&base, &service, &second).await.unwrap();

    port.page_refused.store(true, Ordering::SeqCst);
    port.changes.fetch_add(1, Ordering::SeqCst);
    let ended = timeout(Duration::from_secs(20), async {
        loop {
            if let LiveVoiceServerEvent::Closed { reason, .. } = events.recv().await.unwrap() {
                return reason;
            }
        }
    });
    assert_eq!(ended.await.unwrap(), GOOGLE_AI_TRANSFER_BLOCKED);
    assert!(voice.get_session(&first.session_id).is_none());
    let closed = timeout(Duration::from_secs(20), async {
        loop {
            if let LiveV2Payload::Closed(end) = next(&mut ws).await.payload {
                return end.code;
            }
        }
    });
    assert_eq!(closed.await.unwrap(), LiveV2Code::NotAllowed);
    service.shutdown().await;
    server.abort();
}

/// The page hears whether it may quote chats of linked machines, a phone never does.
#[tokio::test]
async fn a_start_says_whether_linked_chats_may_be_quoted() {
    for allowed in [false, true] {
        let (_dir, service, base, server) = spawn_test_server(false).await;
        let port = Arc::new(TestPort::default());
        port.linked.store(allowed, Ordering::SeqCst);
        assert!(service.attach_live_action_port(port).is_ok());
        let voice = service.live_voice();
        voice.set_codex_starter(Arc::new(Codex::default()));
        for transport in [
            LiveVoiceTransportKind::ByokRealtime,
            LiveVoiceTransportKind::CodexWebrtcV3Byos,
        ] {
            let call = voice
                .start_session(&service, request(transport))
                .await
                .unwrap();
            assert_eq!(call.linked_chats_allowed, allowed, "{transport:?}");
            voice.stop_session(&call.session_id, "done").await.unwrap();
        }
        let page = serde_json::to_value(begin(&base, &service).await).unwrap();
        let answer = page.get("linkedChatsAllowed").and_then(Value::as_bool);
        assert_eq!(answer, allowed.then_some(true), "{page}");
        let phone = phone_start(&service, "device").await;
        let body = axum::body::to_bytes(phone.into_body(), 64 * 1024)
            .await
            .unwrap();
        let phone: Value = serde_json::from_slice(&body).unwrap();
        assert!(phone.get("sessionId").is_some(), "{phone}");
        assert!(phone.get("linkedChatsAllowed").is_none(), "{phone}");
        service.shutdown().await;
        server.abort();
    }
}

/// Every chat of this host may still go there: only what the page was told about linked chats changed.
#[tokio::test]
async fn an_openai_call_ends_when_linked_chats_may_no_longer_be_quoted() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    let port = Arc::new(TestPort::default());
    assert!(service.attach_live_action_port(port.clone()).is_ok());
    let voice = service.live_voice();
    let openai = LiveVoiceTransportKind::ByokRealtime;
    let untold = voice
        .start_session(&service, request(openai))
        .await
        .unwrap();
    port.linked.store(true, Ordering::SeqCst);
    port.changes.fetch_add(1, Ordering::SeqCst);
    let told = voice
        .start_session(&service, request(openai))
        .await
        .unwrap();
    let mut events = voice.get_session(&told.session_id).unwrap().subscribe();
    let page = begin(&base, &service).await;
    let mut ws = connect(&base, &service, &page).await.unwrap();

    port.linked.store(false, Ordering::SeqCst);
    port.changes.fetch_add(1, Ordering::SeqCst);
    let ended = timeout(Duration::from_secs(20), async {
        loop {
            if let LiveVoiceServerEvent::Closed { reason, .. } = events.recv().await.unwrap() {
                return reason;
            }
        }
    });
    assert_eq!(ended.await.unwrap(), GOOGLE_AI_TRANSFER_BLOCKED);
    let closed = timeout(Duration::from_secs(20), async {
        loop {
            if let LiveV2Payload::Closed(end) = next(&mut ws).await.payload {
                return end.code;
            }
        }
    });
    assert_eq!(closed.await.unwrap(), LiveV2Code::NotAllowed);
    assert!(
        voice.get_session(&untold.session_id).is_some(),
        "a call that never quoted them goes on"
    );
    service.shutdown().await;
    server.abort();
}
