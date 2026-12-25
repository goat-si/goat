//! How a call begins, loses its socket, comes back and ends.
use super::super::DetachPolicy;
use super::*;

const LONG: Duration = Duration::from_secs(60);

fn policy(hold: Duration) -> DetachPolicy {
    DetachPolicy {
        hold,
        ping: LONG,
        silence: LONG,
    }
}

async fn connect_caps(
    base: &str,
    service: &SpeechService,
    started: &LiveV2Started,
    caps: &str,
) -> Result<Socket, u16> {
    let mut named = started.clone();
    named.session_id = id(&format!("{}?caps={caps}", started.session_id.as_str()));
    connect(base, service, &named).await
}

fn id(value: &str) -> LiveV2Id {
    LiveV2Id::new(value).unwrap()
}

async fn stop(base: &str, token: Option<&str>, session: &str) -> StatusCode {
    let mut request =
        reqwest::Client::new().post(format!("{base}{}/{session}/stop", v2::SESSIONS_PATH));
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    request.send().await.unwrap().status()
}

async fn start_media(base: &str, service: &SpeechService, media: Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("{base}{}", v2::SESSIONS_PATH))
        .bearer_auth(service.ui_token())
        .json(&json!({"targetRef":"thread:a","media":media}))
        .send()
        .await
        .unwrap()
}

async fn snapshot(ws: &mut Socket) -> LiveV2Snapshot {
    match next(ws).await.payload {
        LiveV2Payload::Snapshot(s) => s,
        other => panic!("expected a snapshot, received {other:?}"),
    }
}

async fn idle(service: &SpeechService) {
    timeout(Duration::from_secs(5), async {
        while service.live_voice().active_session_count() != 0 {
            // discipline-allow: test-fixed-sleep polls inside a bounded wait
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the session lets go");
}

/// The next frame that is a close, whatever is queued before it.
async fn closed(ws: &mut Socket) -> LiveV2Code {
    loop {
        if let LiveV2Payload::Closed(status) = next(ws).await.payload {
            return status.code;
        }
    }
}

#[tokio::test]
async fn stop_route_ends_a_session_that_never_had_a_socket() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    let token = service.ui_token().to_owned();
    let started = begin(&base, &service).await;
    let session = started.session_id.as_str();
    assert_eq!(stop(&base, None, session).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        stop(&base, Some(&token), "not%20an%20id").await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        stop(&base, Some(&token), "live-unknown").await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(stop(&base, Some(&token), session).await, StatusCode::OK);
    // The answer means the microphone and the slot are free: the next start needs no wait.
    assert_eq!(service.live_voice().active_session_count(), 0);
    let again = begin(&base, &service).await;
    assert_eq!(
        stop(&base, Some(&token), session).await,
        StatusCode::NOT_FOUND
    );
    // A phone's session is not the local owner's to stop.
    let phone = phone_start(&service, "device").await;
    let body = axum::body::to_bytes(phone.into_body(), 64 * 1024)
        .await
        .unwrap();
    let phone: LiveV2Started = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        stop(&base, Some(&token), phone.session_id.as_str()).await,
        StatusCode::NOT_FOUND
    );
    let mut ws = connect(&base, &service, &again).await.unwrap();
    snapshot(&mut ws).await;
    assert_eq!(
        stop(&base, Some(&token), again.session_id.as_str()).await,
        StatusCode::OK
    );
    assert_eq!(closed(&mut ws).await, LiveV2Code::UserEnd);
    service.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn webrtc_descriptions_need_a_sha256_fingerprint_in_both_directions() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    let weak = "v=0\r\na=fingerprint:sha-1 00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33\r\n";
    for kind in ["codex_webrtc", "openai_webrtc"] {
        for offer in ["v=0", weak] {
            let response = start_media(&base, &service, json!({"kind":kind,"offer":offer})).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let status: LiveV2Status = response.json().await.unwrap();
            assert_eq!(status.code, LiveV2Code::InvalidFrame);
        }
    }
    service
        .live_voice()
        .set_codex_starter(Arc::new(PlainAnswer));
    let response = start_media(&base, &service, json!({"kind":"codex_webrtc","offer":SDP})).await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(service.live_voice().active_session_count(), 0);
    let legacy = |sdp: &str| {
        serde_json::from_value::<LiveVoiceSessionStartRequest>(json!({
            "mode":"thread_live","threadId":"a","transport":"codex_webrtc_v3_byos","sdpOffer":sdp
        }))
        .unwrap()
    };
    let live = service.live_voice();
    assert!(matches!(
        live.start_session(&service, legacy("v=0")).await,
        Err(super::super::super::LiveVoiceError::InvalidRequest(_))
    ));
    assert!(matches!(
        live.start_session(&service, legacy(SDP)).await,
        Err(super::super::super::LiveVoiceError::Upstream(_))
    ));
    service.shutdown().await;
    server.abort();
}

struct PlainAnswer;
#[async_trait]
impl super::super::super::CodexRealtimeStarter for PlainAnswer {
    fn is_available(&self) -> bool {
        true
    }
    async fn start(
        &self,
        _: goat2_engine_codex::realtime::CodexRealtimeStartRequest,
    ) -> Result<
        super::super::super::StartedCodexSession,
        goat2_engine_codex::realtime::CodexRealtimeError,
    > {
        Ok(super::super::super::StartedCodexSession {
            sdp_answer: "v=0".into(),
            realtime_session_id: None,
            voices: vec![],
            bridge: None,
            events: None,
        })
    }
}

#[tokio::test]
async fn a_lost_socket_can_be_replaced_and_the_call_goes_on() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    service.live_voice().set_detach_policy(policy(LONG));
    let started = begin(&base, &service).await;
    for round in 0..3u32 {
        let mut ws = connect_caps(&base, &service, &started, "reattach")
            .await
            .unwrap();
        let seen = snapshot(&mut ws).await;
        assert_eq!(seen.recent_finals.len(), round as usize);
        send(
            &mut ws,
            &started,
            round + 1,
            "provider_event",
            json!({"type":"final","role":"user","itemId":format!("in-{round}"),"text":"kept"}),
        )
        .await;
        assert_eq!(caption(&mut ws).await.op, LiveV2Op::Final);
        // Dropped without a close frame, as after sleep or a network change.
        drop(ws);
    }
    // The call still holds the microphone and its slot.
    assert_eq!(service.live_voice().active_session_count(), 1);
    assert_eq!(
        stop(&base, Some(service.ui_token()), started.session_id.as_str()).await,
        StatusCode::OK
    );
    assert_eq!(
        connect_caps(&base, &service, &started, "reattach")
            .await
            .err(),
        Some(404)
    );
    service.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn a_page_that_comes_back_replaces_a_socket_the_host_still_trusts() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    service.live_voice().set_detach_policy(policy(LONG));
    let started = begin(&base, &service).await;
    let mut old = connect_caps(&base, &service, &started, "reattach")
        .await
        .unwrap();
    snapshot(&mut old).await;
    // A page that does not ask for it never takes over a call.
    assert_eq!(connect(&base, &service, &started).await.err(), Some(409));
    let mut new = connect_caps(&base, &service, &started, "reattach")
        .await
        .unwrap();
    snapshot(&mut new).await;
    timeout(Duration::from_secs(3), async {
        while let Some(Ok(_)) = old.next().await {}
    })
    .await
    .expect("the old socket ends");
    send(&mut new, &started, 1, "resync", json!({"afterSeq":0})).await;
    snapshot(&mut new).await;
    service.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn only_an_unexpected_loss_of_a_page_that_comes_back_is_held() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    service.live_voice().set_detach_policy(policy(LONG));
    // An older page drops: ended at once, as before.
    let started = begin(&base, &service).await;
    let mut ws = connect(&base, &service, &started).await.unwrap();
    snapshot(&mut ws).await;
    drop(ws);
    idle(&service).await;
    // A page that can come back closes on purpose.
    let started = begin(&base, &service).await;
    let mut ws = connect_caps(&base, &service, &started, "reattach")
        .await
        .unwrap();
    snapshot(&mut ws).await;
    ws.close(None).await.unwrap();
    idle(&service).await;
    // PCM runs through the socket: nothing goes on without it.
    for (kind, held) in [
        (LiveV2Transport::CodexWebrtc, true),
        (LiveV2Transport::OpenaiWebrtc, true),
        (LiveV2Transport::GeminiPcm, false),
        (LiveV2Transport::XaiPcm, false),
        (LiveV2Transport::LocalStt, false),
    ] {
        assert_eq!(super::super::outlives_socket(kind), held);
    }
    service.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn a_held_call_ends_when_nobody_returns_or_the_host_stops() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    service
        .live_voice()
        .set_detach_policy(policy(Duration::from_millis(100)));
    let started = begin(&base, &service).await;
    let mut ws = connect_caps(&base, &service, &started, "reattach")
        .await
        .unwrap();
    snapshot(&mut ws).await;
    drop(ws);
    idle(&service).await;
    assert_eq!(
        connect_caps(&base, &service, &started, "reattach")
            .await
            .err(),
        Some(404)
    );
    service.live_voice().set_detach_policy(policy(LONG));
    let started = begin(&base, &service).await;
    let mut ws = connect_caps(&base, &service, &started, "reattach")
        .await
        .unwrap();
    snapshot(&mut ws).await;
    drop(ws);
    timeout(Duration::from_secs(5), service.shutdown())
        .await
        .expect("shutdown does not wait for the page");
    assert_eq!(service.live_voice().active_session_count(), 0);
    server.abort();
}

#[tokio::test]
async fn a_new_call_replaces_the_owners_held_call_and_no_other() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    service.live_voice().set_detach_policy(policy(LONG));
    assert_eq!(
        phone_start(&service, "device").await.status(),
        StatusCode::CREATED
    );
    let held = begin(&base, &service).await;
    let mut ws = connect_caps(&base, &service, &held, "reattach")
        .await
        .unwrap();
    snapshot(&mut ws).await;
    // An attached call keeps the microphone.
    let busy = start_media(&base, &service, json!({"kind":"openai_webrtc","offer":SDP})).await;
    assert_eq!(busy.status(), StatusCode::CONFLICT);
    drop(ws);
    timeout(Duration::from_secs(5), async {
        loop {
            let next =
                start_media(&base, &service, json!({"kind":"openai_webrtc","offer":SDP})).await;
            if next.status() == StatusCode::CREATED {
                break;
            }
            // The host has not read the end of the old socket yet.
            assert_eq!(next.status(), StatusCode::CONFLICT);
            // discipline-allow: test-fixed-sleep polls inside a bounded wait
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(service.live_voice().active_session_count(), 2);
    service.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn a_silent_socket_counts_as_lost_and_an_answering_one_does_not() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    service.live_voice().set_detach_policy(DetachPolicy {
        hold: Duration::from_millis(50),
        ping: Duration::from_millis(100),
        silence: Duration::from_millis(1500),
    });
    let started = begin(&base, &service).await;
    let mut ws = connect_caps(&base, &service, &started, "reattach")
        .await
        .unwrap();
    snapshot(&mut ws).await;
    // Reading answers the pings.
    let quiet = timeout(Duration::from_millis(2500), async {
        loop {
            let message = ws.next().await.unwrap().unwrap();
            assert!(message.is_ping(), "unexpected {message:?}");
        }
    });
    assert!(quiet.await.is_err());
    assert_eq!(service.live_voice().active_session_count(), 1);
    // A sleeping page reads nothing, and its connection stays open.
    idle(&service).await;
    service.shutdown().await;
    server.abort();
    drop(ws);
}

#[tokio::test]
async fn only_a_page_that_asks_receives_the_approval_payload() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    service.live_voice().set_detach_policy(policy(LONG));
    let port = Arc::new(TestPort::default());
    assert!(service.attach_live_action_port(port.clone()).is_ok());
    let golden: Value = serde_json::from_str(include_str!(
        "../../../../goat2-client-core/tests/fixtures/live-v2-approval.json"
    ))
    .unwrap();
    let frame: LiveV2ServerFrame = serde_json::from_value(golden["withApproval"].clone()).unwrap();
    let LiveV2Payload::Work(work) = frame.payload else {
        panic!("a work frame")
    };
    for (caps, shown) in [("reattach", false), ("approval,reattach", true)] {
        let started = begin(&base, &service).await;
        let updates = port.subscribed.lock().unwrap().clone().unwrap();
        let mut ws = connect_caps(&base, &service, &started, caps).await.unwrap();
        snapshot(&mut ws).await;
        updates.send(LiveUpdate::Work(work.clone())).await.unwrap();
        let LiveV2Payload::Work(sent) = next(&mut ws).await.payload else {
            panic!("a work frame")
        };
        assert_eq!(sent.approval.is_some(), shown);
        assert_eq!(sent.request_id, work.request_id);
        send(&mut ws, &started, 1, "resync", json!({"afterSeq":0})).await;
        assert_eq!(snapshot(&mut ws).await.jobs[0].approval.is_some(), shown);
        assert_eq!(
            stop(&base, Some(service.ui_token()), started.session_id.as_str()).await,
            StatusCode::OK
        );
    }
    service.shutdown().await;
    server.abort();
}

fn closed_notice(reason: Option<&str>) -> Notification {
    Notification::Closed {
        thread_id: "ephemeral".into(),
        reason: reason.map(str::to_owned),
    }
}

#[tokio::test]
async fn a_codex_call_outlives_its_sideband_and_ends_with_the_provider_process() {
    let mut call = test_call(LiveV2Transport::CodexWebrtc, Arc::new(TestPort::default())).await;
    let (tx, rx) = mpsc::channel(4);
    call.media.codex = Some(rx);
    tx.try_send(Notification::Error {
        thread_id: "ephemeral".into(),
        message: "unexpected status 404 Not Found: realtime websocket handshake failed".into(),
    })
    .unwrap();
    tx.try_send(closed_notice(Some("error"))).unwrap();
    // Typed input that needs the lost channel fails without ending the call.
    let (failed, sideband_gone) = tokio::sync::oneshot::channel();
    call.actions.spawn(async move {
        sideband_gone.await.unwrap();
        super::super::Completion {
            revision: 1,
            tool: None,
            result: Err(LiveV2Code::ProviderError),
        }
    });
    let recorder = call.recorder.clone();
    let (mut frames, _) = recorder.lock().unwrap().subscribe();
    let (_attach, rx) = mpsc::channel(1);
    let running = tokio::spawn(async move { call.drive(rx, LONG, None, None, None).await });
    let mut failed = Some(failed);
    for _ in 0..2 {
        let frame = timeout(Duration::from_secs(3), frames.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(frame.payload, LiveV2Payload::Error(s) if s.code == LiveV2Code::ProviderError && s.recoverable)
        );
        if let Some(failed) = failed.take() {
            failed.send(()).unwrap();
        }
    }
    // discipline-allow: test-fixed-sleep nothing may end the call in this time, and there is no event to wait for
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!running.is_finished());
    // The stream itself ends only with the provider process.
    drop(tx);
    let reason = timeout(Duration::from_secs(3), running)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reason, LiveV2Code::Disconnected);
}

#[tokio::test]
async fn a_close_that_is_not_about_the_sideband_ends_the_codex_call() {
    let requested = vec![sideband_warning(), closed_notice(Some("requested"))];
    let other = vec![
        Notification::Error {
            thread_id: "ephemeral".into(),
            message: "rate limit".into(),
        },
        closed_notice(Some("error")),
    ];
    for events in [requested, other] {
        let mut call = test_call(LiveV2Transport::CodexWebrtc, Arc::new(TestPort::default())).await;
        let (tx, rx) = mpsc::channel(4);
        call.media.codex = Some(rx);
        for event in events {
            tx.try_send(event).unwrap();
        }
        let (_attach, rx) = mpsc::channel(1);
        let reason = timeout(
            Duration::from_secs(3),
            call.drive(rx, LONG, None, None, None),
        )
        .await
        .unwrap();
        assert_eq!(reason, LiveV2Code::Disconnected);
    }
}
